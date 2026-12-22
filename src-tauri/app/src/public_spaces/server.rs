//! The HTTP servers of the public spaces: one listener per space on its
//! own port, each in its own thread with its own connection limit, so a
//! space never depends on another. Plain HTTP and read-only for readers:
//! the site, its assets, the JSON of the space, its pages and search, its
//! images and the frame that draws XGraph boards.
//!
//! The Owner edits the space from the site (`/api/owner/*`, `owner.rs`),
//! only from this computer: the connection and the `Host` it names must be
//! this computer's, the session cookie is `HttpOnly` and `SameSite=Strict`,
//! and a change needs JSON and, when the browser sends one, this site's
//! `Origin`. The password never crosses the network.

use std::collections::HashMap;
use std::io::Write;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::backend::BackendError;
use crate::host::{AppHandle, Manager};
use crate::backend::BackendErrorCode;
use crate::server::http::{
    http_body, json_response, json_response_with_headers, read_http_request_limited, request_cookie, request_header_value, request_host,
    request_line_parts, request_query_param, response_with_headers, text_response,
};
use crate::server::rate::RateWindows;

use super::{assistant, metrics, owner};
use super::PublicSpacesState;

pub(super) const AVAILABLE: bool = true;
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(150);
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: usize = 64;
const MAX_REQUEST_BYTES: usize = 16 * 1024;
/// The Owner's saves carry a whole page.
const MAX_OWNER_REQUEST_BYTES: usize = owner::MAX_PAGE_BYTES + 64 * 1024;
const REQUESTS_PER_MINUTE: usize = 600;
const SIGN_INS_PER_MINUTE: usize = 10;
/// The page the Owner edits in runs the app's editor, which needs what the
/// app window allows (as the headless server's interface).
const OWNER_PAGE_SECURITY: &str = "Content-Security-Policy: default-src 'self'; script-src 'self' 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob: https:; media-src 'self' data: blob:; font-src 'self' data:; worker-src 'self' blob:; connect-src 'self'; frame-src 'self' blob: data:; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
const SITE_ENTRY: &str = "public-space.html";
const ASSISTANT_STREAM_ROUTE: &str = "/api/owner/assistant/stream";
/// A reader opened a page: the metrics count it.
const VISIT_ROUTE: &str = "/api/visit";
/// The page runs only its own scripts; images may come from the web.
const PAGE_SECURITY: &str = "Content-Security-Policy: default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' https: data:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";
const XGRAPH_FRAME_ENTRY: &str = "public-space-xgraph.html";
/// An XGraph board runs the note's JavaScript, as in the editor. The page
/// opens this frame sandboxed without its origin, so the board cannot reach
/// the page, its storage or the network; it only lives inside the site.
const XGRAPH_FRAME_SECURITY: &str = "Content-Security-Policy: default-src 'none'; script-src 'self' 'unsafe-inline' 'unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'";
/// The XGraph frame has no origin of its own, so it loads the site's modules
/// as another origin would. They are the same files every visitor gets.
const ASSET_SHARING: &str = "Access-Control-Allow-Origin: *";

pub(crate) struct Running {
    port: u16,
    stop: crate::server::stop::StopSignal,
}

struct Server {
    app: AppHandle,
    id: String,
    port: u16,
    stop: crate::server::stop::StopSignal,
    connections: AtomicUsize,
    rate: Mutex<RateWindows>,
}

/// Who asks: a reader, or someone on this computer (who may sign in as the
/// Owner), and whether that one is signed in. `this_computer` is any
/// connection from this computer, whatever `Host` it names: the readers'
/// metrics leave it out.
#[derive(Clone, Copy)]
struct Caller {
    local: bool,
    owner: bool,
    this_computer: bool,
}

/// Ids of the spaces whose server is listening.
pub(super) fn listening(app: &AppHandle) -> Vec<String> {
    app.state::<PublicSpacesState>().servers.lock().map(|servers| servers.keys().cloned().collect()).unwrap_or_default()
}

/// Starts, restarts (other port) or stops each server so it follows the
/// saved spaces. A space whose port is busy keeps the error for Settings.
pub(super) fn reconfigure(app: &AppHandle) {
    let wanted: HashMap<String, u16> = super::stored_spaces(app).into_iter().filter(|space| space.enabled).map(|space| (space.id, space.port)).collect();
    let state = app.state::<PublicSpacesState>();
    let mut servers = state.servers.lock().unwrap_or_else(|error| error.into_inner());
    servers.retain(|id, running| {
        let keep = wanted.get(id) == Some(&running.port);
        if !keep {
            running.stop.stop();
        }
        keep
    });
    if let Ok(mut errors) = state.errors.lock() {
        errors.retain(|id, _| wanted.contains_key(id));
    }
    owner::forget_sessions_outside(app, &wanted.keys().cloned().collect::<Vec<_>>());
    for (id, port) in wanted {
        if servers.contains_key(&id) {
            continue;
        }
        match start(app, &id, port) {
            Ok(running) => {
                super::remember_error(app, &id, None);
                servers.insert(id, running);
            }
            Err(message) => {
                log::error!("[notia:public-spaces] a space did not start on port {port}");
                super::remember_error(app, &id, Some(message));
            }
        }
    }
}

fn start(app: &AppHandle, id: &str, port: u16) -> Result<Running, String> {
    // The previous listener of this port may still be closing.
    let mut bound = None;
    for _ in 0..10 {
        match TcpListener::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port))) {
            Ok(listener) => {
                bound = Some(listener);
                break;
            }
            Err(_) => std::thread::sleep(ACCEPT_POLL_INTERVAL),
        }
    }
    let listener = bound.ok_or_else(|| format!("El puerto {port} está en uso por otro programa."))?;
    let stop = crate::server::stop::StopSignal::default();
    let server = Arc::new(Server { app: app.clone(), id: id.to_string(), port, stop: stop.clone(), connections: AtomicUsize::new(0), rate: Mutex::new(RateWindows::default()) });
    std::thread::Builder::new()
        .name(format!("notia-public-space-{port}"))
        .spawn(move || run(listener, server))
        .map_err(|_| "No se pudo iniciar el servidor del espacio.".to_string())?;
    Ok(Running { port, stop })
}

fn run(listener: TcpListener, server: Arc<Server>) {
    let stop = server.stop.clone();
    crate::server::stop::accept_until(&listener, &stop, |stream| {
        if server.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            server.connections.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let spawned = std::thread::Builder::new().name("notia-public-space-connection".into()).spawn({
            let server = Arc::clone(&server);
            move || {
                serve(stream, &server);
                server.connections.fetch_sub(1, Ordering::SeqCst);
            }
        });
        if spawned.is_err() {
            server.connections.fetch_sub(1, Ordering::SeqCst);
        }
    });
}

fn serve(mut stream: TcpStream, server: &Server) {
    let _ = stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT));
    let peer = stream.peer_addr().ok().map(|address| address.ip());
    let local_peer = peer.is_some_and(|address| address.is_loopback());
    let peer = peer.map(|address| address.to_string()).unwrap_or_default();
    let allowed = server.rate.lock().map(|mut rate| rate.allow(peer, REQUESTS_PER_MINUTE, Duration::from_secs(60))).unwrap_or(false);
    let limit = if local_peer { MAX_OWNER_REQUEST_BYTES } else { MAX_REQUEST_BYTES };
    let reply = if !allowed {
        text_response("429 Too Many Requests", "Demasiadas solicitudes. Probá de nuevo en un minuto.")
    } else {
        match read_http_request_limited(&mut stream, limit) {
            Ok(request) => {
                let local = local_peer && names_this_computer(&request, server.port);
                let owner = local && owner::is_signed_in(&server.app, &server.id, session_token(&request, server.port));
                let caller = Caller { local, owner, this_computer: local_peer };
                // The Owner's AI chat answers in lines while the agent works.
                if let Some(space) = assistant_stream_space(server, &request, caller) {
                    assistant::serve_stream(&mut stream, &server.app, &space, http_body(&request));
                    return;
                }
                route(server, &request, caller)
            }
            Err(_) => text_response("400 Bad Request", "Solicitud inválida."),
        }
    };
    let _ = stream.write_all(&reply);
    let _ = stream.flush();
}

/// The space whose AI chat the request streams: the Owner's, signed in from
/// this computer, with a change of this site. Any other request, also one
/// to that route that fails these checks, goes through `route_owner`.
fn assistant_stream_space(server: &Server, request: &[u8], caller: Caller) -> Option<crate::backend::public_spaces::PublicSpace> {
    let (method, path) = request_line_parts(request)?;
    let streams = method == "POST" && path == ASSISTANT_STREAM_ROUTE;
    if !(streams && caller.owner && is_same_site_change(request, server.port)) {
        return None;
    }
    super::space(&server.app, &server.id).filter(|space| space.enabled)
}

/// Whether the request names this computer and this port in `Host`: a page
/// of another site that resolves its name to this computer does not.
fn names_this_computer(request: &[u8], port: u16) -> bool {
    request_host(request).is_some_and(|host| {
        ["127.0.0.1", "localhost", "[::1]"].iter().any(|name| host.eq_ignore_ascii_case(&format!("{name}:{port}")))
    })
}

fn session_cookie_name(port: u16) -> String {
    format!("notia_wiki_{port}")
}

/// With "Recordarme" the cookie outlives the browser as long as the session;
/// without it, the browser forgets it when it closes.
fn session_cookie(name: &str, token: &str, remember: bool) -> String {
    let lifetime = if remember { format!("; Max-Age={}", super::sessions::REMEMBERED_LIFETIME.as_secs()) } else { String::new() };
    format!("Set-Cookie: {name}={token}; Path=/; HttpOnly; SameSite=Strict{lifetime}")
}

fn session_token(request: &[u8], port: u16) -> Option<&str> {
    request_cookie(request, &session_cookie_name(port))
}

fn not_found() -> Vec<u8> {
    json_response("404 Not Found", serde_json::json!({ "error": "Esa página no está publicada." }))
}

fn error_reply(error: &crate::backend::BackendError) -> Vec<u8> {
    let status = match error.code {
        BackendErrorCode::InvalidInput => "400 Bad Request",
        BackendErrorCode::Unauthorized => "401 Unauthorized",
        BackendErrorCode::Forbidden => "403 Forbidden",
        BackendErrorCode::NotFound => "404 Not Found",
        BackendErrorCode::Conflict => "409 Conflict",
        BackendErrorCode::Unsupported => "501 Not Implemented",
        _ => "500 Internal Server Error",
    };
    json_response(status, serde_json::json!({ "error": error.message, "code": error.code }))
}

fn reply(result: Result<serde_json::Value, crate::backend::BackendError>) -> Vec<u8> {
    match result {
        Ok(value) => json_response("200 OK", value),
        Err(error) => error_reply(&error),
    }
}

fn body<T: serde::de::DeserializeOwned>(request: &[u8]) -> Result<T, crate::backend::BackendError> {
    serde_json::from_slice(http_body(request)).map_err(|_| crate::backend::BackendError::invalid_input("La solicitud no es válida."))
}

fn is_json(request: &[u8]) -> bool {
    request_header_value(request, "content-type").is_some_and(|value| value.to_ascii_lowercase().starts_with("application/json"))
}

/// A change the browser sends on its own from another site (a form, an
/// image) is not JSON, and a script of another site names its `Origin`.
fn is_same_site_change(request: &[u8], port: u16) -> bool {
    let json = is_json(request);
    let origin_ok = request_header_value(request, "origin").is_none_or(|origin| {
        let origin = origin.trim_end_matches('/');
        ["127.0.0.1", "localhost", "[::1]"].iter().any(|name| origin.eq_ignore_ascii_case(&format!("http://{name}:{port}")))
    });
    json && origin_ok
}

/// `/api/owner/*`: the Owner's session and what it changes.
fn route_owner(server: &Server, request: &[u8], method: &str, path: &str, caller: Caller) -> Vec<u8> {
    let app = &server.app;
    if path == "/api/owner/session" && method == "GET" {
        // The remembered username only fills the form of this computer.
        let username = if caller.local && !caller.owner { super::space(app, &server.id).and_then(|space| owner::remembered_username(app, &space)) } else { None };
        return json_response("200 OK", serde_json::json!({ "available": caller.local, "owner": caller.owner, "username": username }));
    }
    if !caller.local {
        return json_response("403 Forbidden", serde_json::json!({ "error": "La wiki se edita desde la computadora donde corre Notia." }));
    }
    if method == "POST" && !is_same_site_change(request, server.port) {
        return json_response("403 Forbidden", serde_json::json!({ "error": "Origen no autorizado." }));
    }
    let Some(space) = super::space(app, &server.id).filter(|space| space.enabled) else {
        return json_response("404 Not Found", serde_json::json!({ "error": "El espacio no está publicado." }));
    };
    let cookie = session_cookie_name(server.port);
    match (method, path) {
        ("POST", "/api/owner/login") => {
            let allowed = server.rate.lock().map(|mut rate| rate.allow("owner-sign-in".to_string(), SIGN_INS_PER_MINUTE, Duration::from_secs(60))).unwrap_or(false);
            if !allowed {
                return json_response("429 Too Many Requests", serde_json::json!({ "error": "Demasiados intentos. Esperá un minuto." }));
            }
            let input: serde_json::Value = serde_json::from_slice(http_body(request)).unwrap_or_default();
            let username = input.get("username").and_then(serde_json::Value::as_str).unwrap_or_default();
            let password = input.get("password").and_then(serde_json::Value::as_str).unwrap_or_default();
            let remember = input.get("remember").and_then(serde_json::Value::as_bool).unwrap_or(false);
            match owner::sign_in(app, &space, username, password, remember) {
                Ok(token) => {
                    let set_cookie = session_cookie(&cookie, &token, remember);
                    json_response_with_headers("200 OK", serde_json::json!({ "owner": true }), &[&set_cookie])
                }
                Err(error) => error_reply(&error),
            }
        }
        ("POST", "/api/owner/logout") => {
            owner::sign_out(app, session_token(request, server.port));
            let clear = format!("Set-Cookie: {cookie}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0");
            json_response_with_headers("200 OK", serde_json::json!({ "owner": false }), &[&clear])
        }
        _ if !caller.owner => json_response("401 Unauthorized", serde_json::json!({ "error": "Iniciá sesión como Owner para editar." })),
        ("GET", "/api/owner/document") => reply(owner::document(app, &space, &request_query_param(request, "path").unwrap_or_default())),
        ("POST", "/api/owner/save") => reply(body(request).and_then(|payload| owner::save(app, &space, payload))),
        ("POST", "/api/owner/publish") => reply(body(request).and_then(|payload| owner::publish(app, &space, payload))),
        ("POST", "/api/owner/create") => reply(body(request).and_then(|payload| owner::create(app, &space, payload))),
        ("POST", "/api/owner/delete") => reply(body(request).and_then(|payload| owner::delete(app, &space, payload))),
        ("POST", "/api/owner/delete-folder") => reply(body(request).and_then(|payload| owner::delete_folder(app, &space, payload))),
        ("POST", "/api/owner/move") => reply(body(request).and_then(|payload| owner::move_page(app, &space, payload))),
        ("POST", "/api/owner/move-folder") => reply(body(request).and_then(|payload| owner::move_folder(app, &space, payload))),
        ("POST", "/api/owner/rename") => reply(body(request).and_then(|payload| owner::rename(app, &space, payload))),
        ("POST", "/api/owner/merge") => reply(body(request).and_then(|payload| owner::merge(app, &space, payload))),
        ("POST", "/api/owner/discard") => reply(body(request).and_then(|payload| owner::discard(app, &space, payload))),
        ("GET", "/api/owner/metrics") => {
            let query = request_query_param(request, "q").unwrap_or_default();
            reply(super::snapshot(app, &server.id).map(|snapshot| metrics::view(app, &server.id, snapshot.site.order(), &query)))
        }
        ("POST", "/api/owner/metrics/note") => reply(body::<ReaderNotePayload>(request).and_then(|payload| {
            metrics::set_note(app, &server.id, &payload.id, &payload.note).map(|()| serde_json::json!({ "ok": true }))
        })),
        ("GET", "/api/owner/assistant") => json_response("200 OK", assistant::history(app, &space)),
        ("POST", "/api/owner/assistant/answer") => reply(body(request).and_then(|payload| assistant::control(app, &space, payload, false))),
        ("POST", "/api/owner/assistant/cancel") => reply(body(request).and_then(|payload| assistant::control(app, &space, payload, true))),
        ("POST", "/api/owner/assistant/clear") => reply(assistant::clear(app, &space)),
        ("POST", "/api/owner/invoke") => reply(body::<serde_json::Value>(request).and_then(|input| {
            let command = input.get("command").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
            owner::invoke(app, &space, &command, input.get("args").unwrap_or(&serde_json::Value::Null))
        })),
        _ => not_found(),
    }
}

fn route(server: &Server, request: &[u8], caller: Caller) -> Vec<u8> {
    let Some((method, path)) = request_line_parts(request) else {
        return text_response("400 Bad Request", "Solicitud inválida.");
    };
    if path.starts_with("/api/owner/") {
        return route_owner(server, request, method, &path, caller);
    }
    if method == "POST" && path == VISIT_ROUTE {
        return record_visit(server, request, caller);
    }
    if method != "GET" {
        return response_with_headers("405 Method Not Allowed", "text/plain; charset=utf-8", "Este sitio es de solo lectura.".as_bytes(), &["Allow: GET"]);
    }
    if let Some(asset) = path.strip_prefix("/assets/") {
        return serve_asset(&server.app, &format!("assets/{asset}"));
    }
    if path == "/favicon.ico" {
        return text_response("404 Not Found", "No existe.");
    }
    if path == "/xgraph-frame" {
        return serve_xgraph_frame(&server.app);
    }
    let api = path.starts_with("/api/") || path.starts_with("/files/");
    if !api {
        return serve_site(&server.app, caller.owner);
    }
    let snapshot = match super::snapshot(&server.app, &server.id) {
        Ok(snapshot) => snapshot,
        Err(_) => return json_response("503 Service Unavailable", serde_json::json!({ "error": "El espacio no está disponible." })),
    };
    let site = snapshot.site_for(caller.owner);
    match path.as_str() {
        // The Owner's index tags the pages with changes waiting for Merge.
        "/api/space" if caller.owner => json_response("200 OK", site.space_view_with(&super::pending::paths(&server.app, &snapshot.space.library_id))),
        "/api/space" => json_response("200 OK", site.space_view()),
        "/api/page" => match request_query_param(request, "path").and_then(|url| {
            // The Owner reads a page with pending changes as it will be.
            let pending = caller.owner.then(|| site.page_path(&url)).flatten().and_then(|path| owner::pending_source(&server.app, &snapshot.space.library_id, &path));
            site.page_view_with(&url, pending.as_deref())
        }) {
            Some(page) => json_response("200 OK", page),
            None => not_found(),
        },
        "/api/search" => json_response("200 OK", site.search_view(&request_query_param(request, "q").unwrap_or_default())),
        files if files.starts_with("/files/") => match super::file_bytes(&server.app, &snapshot, files) {
            // An SVG opened by itself runs no script of its own.
            Some((bytes, mime)) => response_with_headers("200 OK", mime, &bytes, &["Content-Security-Policy: sandbox"]),
            None => text_response("404 Not Found", "No existe."),
        },
        _ => not_found(),
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisitPayload {
    visitor: String,
    #[serde(default)]
    time_zone: Option<String>,
    /// The page's URL path, as the site shows it.
    #[serde(default)]
    page: Option<String>,
    /// Whether the screen is touch: tells an iPad from a Mac.
    #[serde(default)]
    touch: bool,
}

#[derive(serde::Deserialize)]
struct ReaderNotePayload {
    id: String,
    note: String,
}

/// A reader opened a page. The Owner's computer is not a reader, so what it
/// sends is not counted. JSON keeps another site's page from sending it
/// without asking the browser first.
fn record_visit(server: &Server, request: &[u8], caller: Caller) -> Vec<u8> {
    if caller.this_computer {
        return json_response("200 OK", serde_json::json!({ "counted": false }));
    }
    if !is_json(request) {
        return json_response("415 Unsupported Media Type", serde_json::json!({ "error": "La solicitud no es válida." }));
    }
    let payload: VisitPayload = match body(request) {
        Ok(payload) => payload,
        Err(error) => return error_reply(&error),
    };
    // Only a page readers see counts as read.
    let page = payload.page.as_deref().and_then(|url| super::snapshot(&server.app, &server.id).ok()?.site.page_path(url));
    let user_agent = request_header_value(request, "user-agent");
    let reading = crate::backend::public_spaces::metrics::Reading {
        visitor: &payload.visitor,
        time_zone: payload.time_zone.as_deref(),
        user_agent: user_agent.as_deref(),
        touch: payload.touch,
        page: page.as_deref(),
        at: metrics::now_ms(),
    };
    match metrics::record(&server.app, &server.id, reading) {
        Ok(()) => json_response("200 OK", serde_json::json!({ "counted": true })),
        Err(message) => json_response("400 Bad Request", serde_json::json!({ "error": message })),
    }
}

/// A frontend file of the site. Debug builds read the current `dist/` on
/// disk (kept up to date by the development script); release builds serve
/// the files embedded in the program.
fn asset(app: &AppHandle, relative_path: &str) -> Option<(Vec<u8>, String)> {
    #[cfg(debug_assertions)]
    {
        let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/..")).join("..").join("dist").join(relative_path);
        if let Ok(bytes) = std::fs::read(&path) {
            return Some((bytes, mime_type(relative_path).to_string()));
        }
    }
    app.asset_resolver().get(relative_path.to_string()).map(|asset| (asset.bytes().to_vec(), asset.mime_type().to_string()))
}

#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn mime_type(relative_path: &str) -> &'static str {
    match relative_path.rsplit('.').next().unwrap_or_default().to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn serve_asset(app: &AppHandle, relative_path: &str) -> Vec<u8> {
    if relative_path.contains("..") {
        return text_response("404 Not Found", "No existe.");
    }
    match asset(app, relative_path) {
        Some((bytes, mime)) => response_with_headers("200 OK", &mime, &bytes, &[ASSET_SHARING]),
        None => text_response("404 Not Found", "No existe."),
    }
}

fn serve_xgraph_frame(app: &AppHandle) -> Vec<u8> {
    match asset(app, XGRAPH_FRAME_ENTRY) {
        Some((bytes, _)) => response_with_headers("200 OK", "text/html; charset=utf-8", &bytes, &[XGRAPH_FRAME_SECURITY]),
        None => text_response("503 Service Unavailable", "Los recursos del sitio público no están disponibles."),
    }
}

fn serve_site(app: &AppHandle, owner: bool) -> Vec<u8> {
    let security = if owner { OWNER_PAGE_SECURITY } else { PAGE_SECURITY };
    match asset(app, SITE_ENTRY) {
        Some((bytes, _)) => response_with_headers("200 OK", "text/html; charset=utf-8", &bytes, &[security, "Cache-Control: no-store"]),
        None => text_response("503 Service Unavailable", "Los recursos del sitio público no están disponibles."),
    }
}

/// The address other devices of the network use.
pub(super) fn url(port: u16) -> String {
    format!("http://{}:{port}/", crate::server::network::local_network_ip())
}

pub(super) fn open_in_browser(url: &str) -> Result<(), BackendError> {
    let unavailable = || BackendError::new(crate::backend::BackendErrorCode::Unsupported, "No se pudo abrir el navegador predeterminado.", true);
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn().map(|_| ()).map_err(|_| unavailable())
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::process::Command::new("xdg-open").arg(url).spawn().map(|_| ()).map_err(|_| unavailable())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(headers: &str) -> Vec<u8> {
        format!("POST /api/owner/save HTTP/1.1\r\n{headers}\r\n\r\n{{}}").into_bytes()
    }

    #[test]
    fn only_this_computer_and_this_port_reach_the_owner() {
        assert!(names_this_computer(&request("Host: 127.0.0.1:52490"), 52490));
        assert!(names_this_computer(&request("Host: localhost:52490"), 52490));
        assert!(!names_this_computer(&request("Host: 127.0.0.1:52491"), 52490));
        // A site of the network whose name points here does not.
        assert!(!names_this_computer(&request("Host: wiki.example.com:52490"), 52490));
        assert!(!names_this_computer(&request("Host: 192.168.1.20:52490"), 52490));
    }

    #[test]
    fn a_change_is_json_from_this_site() {
        let json = "Host: 127.0.0.1:52490\r\nContent-Type: application/json";
        assert!(is_same_site_change(&request(json), 52490));
        assert!(is_same_site_change(&request(&format!("{json}\r\nOrigin: http://127.0.0.1:52490")), 52490));
        assert!(!is_same_site_change(&request(&format!("{json}\r\nOrigin: http://evil.example")), 52490));
        assert!(!is_same_site_change(&request("Host: 127.0.0.1:52490\r\nContent-Type: application/x-www-form-urlencoded"), 52490));
        assert_eq!(session_token(&request("Cookie: a=1; notia_wiki_52490=abc"), 52490), Some("abc"));
        assert_eq!(session_token(&request("Cookie: notia_wiki_52491=abc"), 52490), None);
    }

    #[test]
    fn a_reader_counts_and_this_computer_does_not() {
        let (app, _space, folder) = super::super::owner::tests::setup();
        let server = Server { app: app.clone(), id: "wiki".into(), port: 52599, stop: Default::default(), connections: AtomicUsize::new(0), rate: Mutex::new(RateWindows::default()) };
        let visit = |content_type: &str, body: &str| {
            let agent = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";
            format!("POST /api/visit HTTP/1.1\r\nHost: 192.168.1.20:52599\r\nUser-Agent: {agent}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
        };
        let reader = Caller { local: false, owner: false, this_computer: false };
        let body = r#"{"visitor":"0123456789abcdef0123","timeZone":"Europe/Madrid","page":"/Wiki/uno","touch":true}"#;
        let counted = |reply: Vec<u8>| String::from_utf8_lossy(&reply).contains(r#""counted":true"#);
        assert!(counted(route(&server, &visit("application/json", body), reader)));
        // The Owner's computer, signed in or not, is not a reader.
        assert!(!counted(route(&server, &visit("application/json", body), Caller { local: true, owner: false, this_computer: true })));
        // A form of another site is not JSON.
        assert!(String::from_utf8_lossy(&route(&server, &visit("text/plain", body), reader)).starts_with("HTTP/1.1 415"));
        let view = metrics::view(&app, "wiki", super::super::snapshot(&app, "wiki").expect("snapshot").site.order(), "");
        assert_eq!(view["visitors"], 1);
        assert_eq!(view["readers"][0]["country"], "ES");
        assert_eq!(view["readers"][0]["pagesRead"], 1);
        assert_eq!(view["readers"][0]["device"], "Teléfono");
        assert_eq!(view["readers"][0]["system"], "Android");
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn a_remembered_session_outlives_the_browser() {
        assert_eq!(session_cookie("notia_wiki_1", "abc", false), "Set-Cookie: notia_wiki_1=abc; Path=/; HttpOnly; SameSite=Strict");
        assert_eq!(session_cookie("notia_wiki_1", "abc", true), "Set-Cookie: notia_wiki_1=abc; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000");
    }
}
