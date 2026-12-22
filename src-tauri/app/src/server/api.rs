//! HTTPS + WebSocket API of a Notia server, shared by the headless mode
//! (`notia --headless`) and the Host mode of the app window.
//!
//! Routes:
//! - `GET /api/health`: liveness, protocol version and the library served
//!   (public), what a client's «Probar conexión» calls.
//! - `GET /api/auth/status`: whether the library served is locked or waits
//!   for the Owner's first password (public).
//! - `POST /api/auth/login` `{ username, password }` (the library's Owner)
//!   or `{ password }` (the headless server's own password),
//!   `POST /api/auth/logout`, `GET /api/session`: session in an `HttpOnly`
//!   cookie.
//! - `POST /api/auth/first-login|create-password|change-password`: the
//!   Owner's first password and password change (public, rate limited).
//! - `GET /api/capabilities`: commands a remote client may call.
//! - `POST /api/invoke` `{ command, args }`: runs a command of the registry
//!   and answers `{ result }` or `{ error }` (the backend error as is).
//! - `GET /api/file?path=`: a file of a registered library.
//! - `PUT /api/sync/upload?libraryId=&path=&modifiedMs=`: a file of a
//!   copy, its bytes as the body (streamed to disk, up to 2 GiB).
//! - `GET /api/sync/wait?after=N&locationRequests=R&holdMs=M`: answers
//!   `{ revision, locationRequests }` when the library served changed after
//!   revision `N`, the computer asked its phones for their location after
//!   request `R`, or after `M` ms without either (long polling, for the
//!   copies of a Host).
//! - `GET /api/events[?since=N]` (WebSocket): every event of the
//!   application as `{ seq, event, payload }`.
//! - `POST /api/browser/*` and `POST /api/meeting-call/*`: the ColdPass
//!   and NotIA Chrome extensions (`browser`, `meeting_call`), without a
//!   sign-in and only from this computer or the same local network
//!   (`extension`), also over plain HTTP.
//! - Anything else: files of the interface, when the server has them.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::RngCore;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::Value;
use tungstenite::{accept_with_config, protocol::WebSocketConfig, Message};

use super::events::EventHub;
use super::http::{
    finish_http_request, http_body, http_redirect, is_websocket_upgrade, json_response, json_response_with_headers, read_http_head, read_http_request_limited,
    request_cookie, request_line_parts, request_origin_is_expected, request_query_param, response,
    response_with_headers, serve_http_redirect, text_response, websocket_timeout, PrefixedStream,
};
use super::owner;
use super::rate::RateWindows;
use crate::host::{AppContext, AssetSource, DataDirLock};
use crate::registry::{dispatch_app_invoke, is_remote_command, Dispatch, COMMAND_NAMES, LOCAL_ONLY_COMMANDS};

#[cfg(not(target_os = "android"))]
mod browser;
mod extension;
#[cfg(not(target_os = "android"))]
mod meeting_call;

pub(crate) const PROTOCOL_VERSION: u16 = crate::backend::connection::HOST_PROTOCOL_VERSION;
const SESSION_COOKIE: &str = "notia_session";
const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_SESSIONS: usize = 64;
const MAX_CONNECTIONS: usize = 128;
/// Chat attachments travel inside commands, so requests may be large.
const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
const MAX_EVENT_CLIENT_MESSAGE_BYTES: usize = 64 * 1024;
/// The extension sends a page address and a sign-in, never files.
const MAX_BROWSER_REQUEST_BYTES: usize = 64 * 1024;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(5);
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(50);
const EVENT_PING_INTERVAL: Duration = Duration::from_secs(30);
const INVOKES_PER_MINUTE: usize = 3_000;
/// Largest library file served to the interface (images, attachments).
const MAX_LIBRARY_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Policy of the interface pages: the same the app window uses, with the
/// server origin for requests and WebSocket, and no framing by other sites.
/// Inline and evaluated scripts are needed by XGraph and the editors.
const INTERFACE_CONTENT_SECURITY_POLICY: &str = "Content-Security-Policy: default-src 'self'; \
    script-src 'self' 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
    img-src 'self' data: blob: https:; media-src 'self' data: blob:; font-src 'self' data:; \
    worker-src 'self' blob:; connect-src 'self'; frame-src 'self' blob: data:; object-src 'none'; \
    base-uri 'self'; form-action 'self'; frame-ancestors 'none'";
/// Label of the "window" remote clients act from.
const REMOTE_WINDOW_LABEL: &str = "remote";
/// The daemon's window acts as the app window of this computer.
const LOCAL_WINDOW_LABEL: &str = "main";

/// What the server is, as `/api/health` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerKind {
    Headless,
    Host,
    /// The daemon of this computer (`notia --daemon`): plain HTTP on
    /// 127.0.0.1 only, for the app window of the same computer, which
    /// authenticates with the daemon's token (`x-notia-token` header, or
    /// `token` in the query of a file or of the events).
    Local,
}

impl ServerKind {
    fn id(self) -> &'static str {
        match self {
            Self::Headless => "headless",
            Self::Host => "host",
            Self::Local => "local",
        }
    }
}

pub(crate) struct ApiServer {
    pub(crate) app: AppContext,
    pub(crate) hub: Arc<EventHub>,
    pub(crate) assets: Option<Arc<dyn AssetSource>>,
    pub(crate) kind: ServerKind,
    /// Folder of the headless server's own password; the Host mode signs in
    /// only the library's Owner.
    pub(crate) server_dir: Option<PathBuf>,
    pub(crate) stop: super::stop::StopSignal,
    sessions: Mutex<HashMap<String, Instant>>,
    rates: Mutex<RateWindows>,
    connections: AtomicUsize,
    /// The daemon's token (`ServerKind::Local`).
    local_token: Option<String>,
    /// The daemon's pickers, which its window shows (`ServerKind::Local`).
    dialogs: Option<Arc<super::daemon_dialogs::RelayDialogs>>,
    _lock: Option<DataDirLock>,
}

impl ApiServer {
    pub(crate) fn new(
        app: AppContext,
        hub: Arc<EventHub>,
        assets: Option<Arc<dyn AssetSource>>,
        kind: ServerKind,
        server_dir: Option<PathBuf>,
        lock: Option<DataDirLock>,
    ) -> Self {
        Self {
            app,
            hub,
            assets,
            kind,
            server_dir,
            stop: super::stop::StopSignal::default(),
            sessions: Mutex::new(HashMap::new()),
            rates: Mutex::new(RateWindows::default()),
            connections: AtomicUsize::new(0),
            local_token: None,
            dialogs: None,
            _lock: lock,
        }
    }

    /// The daemon's server, which accepts `token`.
    pub(crate) fn with_local_token(mut self, token: String) -> Self {
        self.local_token = Some(token);
        self
    }

    /// The daemon's pickers, answered by its window.
    pub(crate) fn with_dialogs(mut self, dialogs: Arc<super::daemon_dialogs::RelayDialogs>) -> Self {
        self.dialogs = Some(dialogs);
        self
    }

    /// The request carries the daemon's token.
    fn local_session(&self, request: &[u8]) -> Option<String> {
        let token = self.local_token.as_deref()?;
        let given = super::http::request_header_value(request, "x-notia-token").or_else(|| request_query_param(request, "token"))?;
        constant_time_equals(given.trim().as_bytes(), token.as_bytes()).then(|| token.to_string())
    }

    fn stopped(&self) -> bool {
        self.stop.is_stopped()
    }

    fn allow(&self, key: String, limit: usize) -> bool {
        self.rates
            .lock()
            .is_ok_and(|mut rates| rates.allow(key, limit, Duration::from_secs(60)))
    }

    fn session_active(&self, token: &str) -> bool {
        if self.stopped() {
            return false;
        }
        if self.local_token.as_deref().is_some_and(|local| constant_time_equals(local.as_bytes(), token.as_bytes())) {
            return true;
        }
        let Ok(mut sessions) = self.sessions.lock() else {
            return false;
        };
        match sessions.get(token) {
            Some(expires) if *expires > Instant::now() => true,
            Some(_) => {
                sessions.remove(token);
                false
            }
            None => false,
        }
    }

    fn open_session(&self) -> Option<String> {
        let mut bytes = [0_u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut sessions = self.sessions.lock().ok()?;
        let now = Instant::now();
        sessions.retain(|_, expires| *expires > now);
        if sessions.len() >= MAX_SESSIONS {
            let oldest = sessions.iter().min_by_key(|(_, expires)| **expires).map(|(token, _)| token.clone())?;
            sessions.remove(&oldest);
        }
        sessions.insert(token.clone(), now + SESSION_TTL);
        Some(token)
    }

    fn close_session(&self, token: &str) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.remove(token);
        }
    }

    /// Ends every session (the Owner's password changed).
    fn close_all_sessions(&self) {
        if let Ok(mut sessions) = self.sessions.lock() {
            sessions.clear();
        }
    }
}

fn constant_time_equals(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && left.iter().zip(right).fold(0_u8, |difference, (a, b)| difference | (a ^ b)) == 0
}

/// Accepts the daemon's connections (plain HTTP on 127.0.0.1) until the
/// server is stopped.
pub(crate) fn run_plain(listener: TcpListener, server: Arc<ApiServer>) {
    accept_until_stopped(listener, server, "notia-daemon-connection", |stream, server| {
        let _ = stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT));
        if let Ok(raw) = stream.try_clone() {
            serve_request(stream, &raw, server, "127.0.0.1");
        }
    });
}

/// Accepts connections until the server is stopped.
pub(crate) fn run(listener: TcpListener, server: Arc<ApiServer>, tls: Arc<ServerConfig>) {
    accept_until_stopped(listener, server, "notia-api-connection", move |stream, server| serve_connection(stream, server, Arc::clone(&tls)));
}

/// Serves each accepted connection on its own thread, up to
/// `MAX_CONNECTIONS` at once, until the server is stopped.
fn accept_until_stopped(
    listener: TcpListener,
    server: Arc<ApiServer>,
    thread_name: &'static str,
    serve: impl Fn(TcpStream, &ApiServer) + Clone + Send + 'static,
) {
    let stop = server.stop.clone();
    super::stop::accept_until(&listener, &stop, |stream| {
        if server.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            server.connections.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let spawned = std::thread::Builder::new().name(thread_name.into()).spawn({
            let server = Arc::clone(&server);
            let serve = serve.clone();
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

fn serve_connection(stream: TcpStream, server: &ApiServer, tls: Arc<ServerConfig>) {
    let _ = stream.set_read_timeout(Some(REQUEST_READ_TIMEOUT));
    let peer = stream.peer_addr().map(|address| address.ip().to_string()).unwrap_or_else(|_| "unknown".into());
    let mut first_byte = [0_u8; 1];
    let is_tls = matches!(stream.peek(&mut first_byte), Ok(1)) && first_byte[0] == 22;
    if !is_tls {
        if extension::peer_is_local(&peer) {
            serve_local_plain(stream, server, &peer);
        } else {
            serve_http_redirect(stream);
        }
        return;
    }
    let Ok(raw) = stream.try_clone() else {
        return;
    };
    let Ok(connection) = ServerConnection::new(tls) else {
        return;
    };
    serve_request(StreamOwned::new(connection, stream), &raw, server, &peer);
}

/// Plain HTTP from this computer or the local network: the routes of the
/// extensions are served (Chrome does not let an extension reach a
/// self-signed HTTPS address); anything else is sent to HTTPS as from any
/// other address.
fn serve_local_plain(mut stream: TcpStream, server: &ApiServer, peer: &str) {
    let response = match read_http_request_limited(&mut stream, MAX_BROWSER_REQUEST_BYTES) {
        Ok(request) => match request_line_parts(&request) {
            #[cfg(not(target_os = "android"))]
            Some((method, path)) if path.starts_with("/api/browser/") => browser::route(&request, method, &path, server, peer),
            #[cfg(not(target_os = "android"))]
            Some((method, path)) if path.starts_with("/api/meeting-call/") => {
                meeting_call::route(&request, method, &path, server, peer)
            }
            _ => http_redirect(&request),
        },
        Err(status) => text_response(status, "Solicitud HTTP inválida."),
    };
    let _ = stream.write_all(&response);
}

fn session_cookie(token: &str, max_age: u64) -> String {
    format!("Set-Cookie: {SESSION_COOKIE}={token}; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age={max_age}")
}

fn error_body(status: &str, message: &str) -> Vec<u8> {
    json_response(status, serde_json::json!({ "error": message }))
}

fn serve_request<S: Read + Write>(mut stream: S, raw: &TcpStream, server: &ApiServer, peer: &str) {
    let head = match read_http_head(&mut stream, MAX_HEAD_BYTES) {
        Ok(head) => head,
        Err(status) => {
            let _ = stream.write_all(&text_response(status, "Solicitud HTTP inválida."));
            return;
        }
    };
    // A copy's upload streams its body to a file (`sync_upload`); any other
    // request is read whole, up to `MAX_REQUEST_BYTES`.
    if request_line_parts(&head).is_some_and(|(method, path)| method == "PUT" && path == "/api/sync/upload") {
        let session = request_cookie(&head, SESSION_COOKIE).filter(|token| server.session_active(token)).is_some();
        let response = if !session {
            error_body("401 Unauthorized", "Iniciá sesión para continuar.")
        } else if !request_origin_is_expected(&head) {
            error_body("403 Forbidden", "Origen no autorizado.")
        } else {
            sync_upload(&head, &mut stream, server)
        };
        let _ = stream.write_all(&response);
        return;
    }
    let request = match finish_http_request(&mut stream, head, MAX_REQUEST_BYTES) {
        Ok(request) => request,
        Err(status) => {
            let _ = stream.write_all(&text_response(status, "Solicitud HTTP inválida."));
            return;
        }
    };
    let Some((method, path)) = request_line_parts(&request) else {
        let _ = stream.write_all(&text_response("400 Bad Request", "Solicitud inválida."));
        return;
    };
    let local = server.kind == ServerKind::Local;
    // The daemon's window lives on another origin (the app's own): every
    // answer allows it, and a preflight is answered here.
    if local && method == "OPTIONS" {
        let _ = stream.write_all(&with_cors(response_with_headers("204 No Content", "text/plain", b"", &[]), &request));
        return;
    }
    let session = request_cookie(&request, SESSION_COOKIE)
        .filter(|token| server.session_active(token))
        .map(str::to_owned)
        .or_else(|| server.local_session(&request));

    if method == "GET" && path == "/api/events" {
        let Some(session) = session else {
            let _ = stream.write_all(&error_body("401 Unauthorized", "Iniciá sesión para continuar."));
            return;
        };
        let upgrade = if local { super::http::is_websocket_upgrade_any_origin(&request) } else { is_websocket_upgrade(&request) };
        if !upgrade {
            let _ = stream.write_all(&text_response("426 Upgrade Required", "Esta ruta requiere WebSocket."));
            return;
        }
        let _ = raw.set_read_timeout(Some(EVENT_POLL_INTERVAL));
        let since = request_query_param(&request, "since").and_then(|value| value.parse::<u64>().ok());
        serve_events(PrefixedStream::new(request, stream), server, &session, since);
        return;
    }

    let response = route(&request, method, &path, session.as_deref(), server, peer);
    let response = if local { with_cors(response, &request) } else { response };
    let _ = stream.write_all(&response);
}

/// `response` with the headers that let the daemon's window (another
/// origin of this same computer) read it. The token is the credential.
fn with_cors(response: Vec<u8>, request: &[u8]) -> Vec<u8> {
    let origin = super::http::request_header_value(request, "origin").unwrap_or_else(|| "*".to_string());
    let Some(line_end) = response.windows(2).position(|window| window == b"\r\n") else {
        return response;
    };
    let headers = format!(
        "\r\nAccess-Control-Allow-Origin: {origin}\r\nVary: Origin\r\nAccess-Control-Allow-Headers: content-type, x-notia-token\r\nAccess-Control-Allow-Methods: GET, POST, PUT, OPTIONS\r\nAccess-Control-Max-Age: 600"
    );
    let mut out = Vec::with_capacity(response.len() + headers.len());
    out.extend_from_slice(&response[..line_end]);
    out.extend_from_slice(headers.as_bytes());
    out.extend_from_slice(&response[line_end..]);
    out
}

fn route(request: &[u8], method: &str, path: &str, session: Option<&str>, server: &ApiServer, peer: &str) -> Vec<u8> {
    let is_api = path == "/api" || path.starts_with("/api/");
    // The extensions' own origin and token; see `extension`.
    #[cfg(not(target_os = "android"))]
    if path.starts_with("/api/browser/") {
        return browser::route(request, method, path, server, peer);
    }
    #[cfg(not(target_os = "android"))]
    if path.starts_with("/api/meeting-call/") {
        return meeting_call::route(request, method, path, server, peer);
    }
    // The daemon's window is another origin; its token is checked instead.
    let local = server.kind == ServerKind::Local && session.is_some();
    if method == "POST" && !local && !request_origin_is_expected(request) {
        return error_body("403 Forbidden", "Origen no autorizado.");
    }
    match (method, path) {
        ("GET", "/api/health") => health(server),
        ("GET", "/api/auth/status") => auth_status(server),
        ("POST", "/api/auth/login") => login(http_body(request), server, peer),
        ("POST", "/api/auth/logout") => {
            if let Some(token) = session {
                server.close_session(token);
            }
            json_response_with_headers("200 OK", serde_json::json!({ "ok": true }), &[&session_cookie("", 0)])
        }
        ("POST", "/api/auth/first-login" | "/api/auth/create-password" | "/api/auth/change-password") => {
            owner_password_flow(path, http_body(request), server, peer)
        }
        ("GET", "/api/session") => json_response("200 OK", serde_json::json!({ "authenticated": session.is_some() })),
        _ if is_api && session.is_none() => error_body("401 Unauthorized", "Iniciá sesión para continuar."),
        ("GET", "/api/capabilities") => json_response("200 OK", if server.kind == ServerKind::Local { local_capabilities() } else { capabilities() }),
        ("GET", "/api/file") => serve_library_file(request, &server.app),
        ("GET", "/api/sync/wait") => sync_wait(request, server),
        ("POST", "/api/daemon/stop") if server.kind == ServerKind::Local => {
            // The window asks it when «Mantener Notia activo» was turned off.
            server.stop.stop();
            json_response("200 OK", serde_json::json!({ "ok": true }))
        }
        ("POST", "/api/daemon/dialog") if server.kind == ServerKind::Local => daemon_dialog_answer(http_body(request), server),
        ("POST", "/api/daemon/native") if server.kind == ServerKind::Local => daemon_native_answer(http_body(request), server),
        ("POST", "/api/invoke") => {
            let session = session.unwrap_or_default();
            // Collaborative editing sends a message every few keystrokes.
            if !server.allow(format!("invoke:{session}"), INVOKES_PER_MINUTE) {
                return json_response_with_headers(
                    "429 Too Many Requests",
                    serde_json::json!({ "error": "Demasiadas operaciones. Esperá unos segundos.", "retryable": true }),
                    &["Retry-After: 30"],
                );
            }
            invoke(http_body(request), server)
        }
        _ if is_api => error_body("404 Not Found", "No existe."),
        ("GET", _) | ("HEAD", _) => serve_static(server.assets.as_deref(), path),
        _ => error_body("405 Method Not Allowed", "Método no permitido."),
    }
}

/// Headers of a request, read before deciding how to read its body.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// `PUT /api/sync/upload?libraryId=&path=&modifiedMs=`: a file of a copy,
/// as it is (`host_sync::host_sync_upload`). Answers `{ result }` or
/// `{ error }` like `/api/invoke`.
fn sync_upload<S: Read>(head: &[u8], stream: &mut S, server: &ApiServer) -> Vec<u8> {
    let Some(header_end) = super::http::find_header_end(head) else {
        return error_body("400 Bad Request", "Solicitud inválida.");
    };
    let length = super::http::parse_content_length(&head[..header_end]) as u64;
    let query = |name: &str| request_query_param(head, name).unwrap_or_default();
    let modified_ms = query("modifiedMs").parse::<i64>().unwrap_or_default();
    let first = &head[header_end + 4..];
    let reply = crate::host_sync::host_sync_upload(&server.app, &query("libraryId"), &query("path"), modified_ms, length, first, stream);
    match reply {
        Ok(file) => json_response("200 OK", serde_json::json!({ "result": file })),
        Err(error) => json_response("400 Bad Request", serde_json::json!({ "error": error })),
    }
}

/// Longest a `/api/sync/wait` is held without changes.
const MAX_SYNC_HOLD: Duration = Duration::from_secs(30);

/// Long polling of the copies: answers the change count of this process
/// (`sync_signal`) once it differs from `after`, or when the hold ends. The
/// count starts over when the host restarts; a copy treats any different
/// count as a change.
fn sync_wait(request: &[u8], server: &ApiServer) -> Vec<u8> {
    #[cfg(not(target_os = "android"))]
    if let Some(root) = crate::host_sync::served_root(&server.app) {
        // The served library is watched from the first copy that asks, and
        // follows the selected library when it changes.
        crate::sync_signal::watch_folder(&root, || false);
    }
    let after = request_query_param(request, "after").and_then(|value| value.parse::<u64>().ok());
    let hold = request_query_param(request, "holdMs")
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_default()
        .min(MAX_SYNC_HOLD);
    let requests_after = request_query_param(request, "locationRequests").and_then(|value| value.parse::<u64>().ok());
    let (revision, location_requests) = match after {
        Some(after) => crate::sync_signal::wait_change(after, requests_after, hold),
        None => (crate::sync_signal::generation(), crate::sync_signal::location_requests()),
    };
    json_response("200 OK", serde_json::json!({ "revision": revision, "locationRequests": location_requests }))
}

fn health(server: &ApiServer) -> Vec<u8> {
    let library = crate::library_catalog::selected_library(&server.app);
    json_response(
        "200 OK",
        serde_json::json!({
            "ok": true,
            "app": "notia",
            "protocolVersion": PROTOCOL_VERSION,
            "mode": server.kind.id(),
            "platform": std::env::consts::OS,
            "libraryId": library.as_ref().map(|library| library.id.clone()),
            "library": library.map(|library| library.name),
            // How much this computer processes: a computer that syncs with
            // it decides with it which one runs the library's services.
            "device": crate::device_role::local_power(&server.app),
            // The host's clock, in ms: a copy measures how far its own is.
            "now": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis() as u64)
                .unwrap_or_default(),
        }),
    )
}

#[cfg(not(target_os = "android"))]
fn auth_status(server: &ApiServer) -> Vec<u8> {
    match crate::app_auth::host_status(&server.app) {
        Ok(status) => json_response("200 OK", status),
        Err(error) => json_response("400 Bad Request", serde_json::json!({ "error": error })),
    }
}

/// The window's answer to a picker the daemon asked it to show.
fn daemon_dialog_answer(body: &[u8], server: &ApiServer) -> Vec<u8> {
    let Some((id, path)) = super::daemon_dialogs::parse_answer(body) else {
        return error_body("400 Bad Request", "Respuesta del selector inválida.");
    };
    let taken = server.dialogs.as_ref().is_some_and(|dialogs| dialogs.answer(id, path));
    json_response("200 OK", serde_json::json!({ "ok": taken }))
}

fn daemon_native_answer(body: &[u8], server: &ApiServer) -> Vec<u8> {
    let Some((id, result)) = super::daemon_dialogs::parse_native_answer(body) else {
        return error_body("400 Bad Request", "Respuesta nativa inválida.");
    };
    let taken = server.dialogs.as_ref().is_some_and(|dialogs| dialogs.answer_native(id, result));
    json_response("200 OK", serde_json::json!({ "ok": taken }))
}

/// What the daemon offers its window: every command of the registry. The
/// native pickers are shown by the window (`daemon_dialogs`).
fn local_capabilities() -> Value {
    let commands: Vec<&str> = COMMAND_NAMES.to_vec();
    serde_json::json!({
        "protocolVersion": PROTOCOL_VERSION,
        "platform": std::env::consts::OS,
        "commands": commands,
        "localOnlyCommands": [],
    })
}

pub(crate) fn capabilities() -> Value {
    let remote: Vec<&str> = COMMAND_NAMES.iter().copied().filter(|command| is_remote_command(command)).collect();
    serde_json::json!({
        "protocolVersion": PROTOCOL_VERSION,
        "platform": std::env::consts::OS,
        "commands": remote,
        "localOnlyCommands": LOCAL_ONLY_COMMANDS,
    })
}

fn too_many_attempts() -> Vec<u8> {
    json_response_with_headers(
        "429 Too Many Requests",
        serde_json::json!({ "error": "Demasiados intentos. Esperá un minuto.", "retryable": true }),
        &["Retry-After: 60"],
    )
}

#[cfg(not(target_os = "android"))]
fn login(body: &[u8], server: &ApiServer, peer: &str) -> Vec<u8> {
    if !server.allow(format!("login:{peer}"), 30) {
        return too_many_attempts();
    }
    let input = serde_json::from_slice::<Value>(body).unwrap_or(Value::Null);
    let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
    let Some(password) = text("password") else {
        return error_body("400 Bad Request", "Falta la contraseña.");
    };
    let signed_in = match (text("username"), &server.server_dir) {
        // The library's Owner: the same sign-in as the app, which also
        // unlocks the library here.
        (Some(username), _) => crate::app_auth::host_sign_in(&server.app, &username, &password).map_err(|error| error.message),
        (None, Some(server_dir)) if owner::verify_owner_password(server_dir, &password) => Ok(()),
        (None, Some(_)) => Err("Contraseña incorrecta.".to_string()),
        (None, None) => Err("Iniciá sesión con el usuario Owner de la biblioteca.".to_string()),
    };
    if let Err(message) = signed_in {
        return error_body("401 Unauthorized", &message);
    }
    match server.open_session() {
        Some(token) => json_response_with_headers(
            "200 OK",
            serde_json::json!({ "ok": true }),
            &[&session_cookie(&token, SESSION_TTL.as_secs())],
        ),
        None => error_body("500 Internal Server Error", "No se pudo abrir la sesión."),
    }
}

/// «Primer inicio» and «Cambiar contraseña» of the library's Owner, as the
/// app's sign-in window runs them, for the library this server shows.
#[cfg(not(target_os = "android"))]
fn owner_password_flow(path: &str, body: &[u8], server: &ApiServer, peer: &str) -> Vec<u8> {
    if !server.allow(format!("password:{peer}"), 10) {
        return too_many_attempts();
    }
    let input = serde_json::from_slice::<Value>(body).unwrap_or(Value::Null);
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let result = match path {
        "/api/auth/first-login" => crate::app_auth::host_first_login(&server.app, &text("username")),
        "/api/auth/create-password" => crate::app_auth::host_create_password(&server.app, &text("username"), &text("password")),
        _ => crate::app_auth::host_change_password(&server.app, &text("username"), &text("current"), &text("new")).inspect(|_| {
            // Sessions opened with the old password end.
            server.close_all_sessions();
        }),
    };
    match result {
        Ok(()) => json_response("200 OK", serde_json::json!({ "ok": true })),
        Err(error) => json_response("400 Bad Request", serde_json::json!({ "error": error })),
    }
}

// Android only serves its own window from the backend's process (with the
// token): the sign-in of the Host mode does not exist there.
#[cfg(target_os = "android")]
fn auth_status(_server: &ApiServer) -> Vec<u8> {
    error_body("404 Not Found", "No existe.")
}

#[cfg(target_os = "android")]
fn login(_body: &[u8], _server: &ApiServer, _peer: &str) -> Vec<u8> {
    error_body("404 Not Found", "No existe.")
}

#[cfg(target_os = "android")]
fn owner_password_flow(_path: &str, _body: &[u8], _server: &ApiServer, _peer: &str) -> Vec<u8> {
    error_body("404 Not Found", "No existe.")
}

fn invoke(body: &[u8], server: &ApiServer) -> Vec<u8> {
    let Ok(request) = serde_json::from_slice::<Value>(body) else {
        return error_body("400 Bad Request", "Solicitud inválida.");
    };
    let command = request.get("command").and_then(Value::as_str).unwrap_or_default();
    let allowed = match server.kind {
        // The daemon's window is on this same computer.
        ServerKind::Local => COMMAND_NAMES.contains(&command),
        _ => is_remote_command(command),
    };
    if !allowed {
        return error_body("403 Forbidden", "Esta operación solo está disponible en el equipo que ejecuta Notia.");
    }
    // The clients of a host act with their own label: some settings belong
    // to the host alone (Telegram).
    let window_label = match server.kind {
        ServerKind::Headless => REMOTE_WINDOW_LABEL,
        ServerKind::Host => crate::registry::CLIENT_WINDOW_LABEL,
        ServerKind::Local => LOCAL_WINDOW_LABEL,
    };
    let reply = match dispatch_app_invoke(&server.app, window_label, &request) {
        Dispatch::Ready(reply) => reply,
        Dispatch::Pending(task) => crate::host::async_runtime::block_on(task),
    };
    match reply {
        Ok(result) => json_response("200 OK", serde_json::json!({ "result": result })),
        Err(error) => json_response("400 Bad Request", serde_json::json!({ "error": error })),
    }
}

/// A file of a registered library, for the interface to show (images).
/// Served sandboxed so an SVG or HTML file cannot run scripts on this origin.
fn serve_library_file(request: &[u8], app: &AppContext) -> Vec<u8> {
    use crate::host::Manager;
    let Some(path) = request_query_param(request, "path").filter(|path| !path.trim().is_empty()) else {
        return error_body("400 Bad Request", "Falta la ruta del archivo.");
    };
    let path = Path::new(&path);
    let registry = app.state::<crate::library_registry::LibraryBindingRegistry>();
    if !registry.contains_desktop_path(path) {
        // Android's backend process: a file of the selected library's folder.
        #[cfg(target_os = "android")]
        return serve_android_library_file(app, &path.to_string_lossy());
        #[cfg(not(target_os = "android"))]
        return error_body("403 Forbidden", "La ruta está fuera de las bibliotecas registradas.");
    }
    let Ok(metadata) = std::fs::metadata(path) else {
        return error_body("404 Not Found", "No existe.");
    };
    if !metadata.is_file() {
        return error_body("404 Not Found", "No existe.");
    }
    if metadata.len() > MAX_LIBRARY_FILE_BYTES {
        return error_body("413 Payload Too Large", "El archivo supera el tamaño permitido.");
    }
    match std::fs::read(path) {
        Ok(bytes) => response_with_headers(
            "200 OK",
            super::assets::mime_type(&path.to_string_lossy()),
            &bytes,
            &["Content-Security-Policy: sandbox"],
        ),
        Err(_) => error_body("404 Not Found", "No existe."),
    }
}

/// A file of the selected library on Android (images of the notes, with the
/// backend in its own process): resolved under the library's SAF tree, as
/// every SAF read is; nothing outside that tree is served.
#[cfg(target_os = "android")]
fn serve_android_library_file(app: &AppContext, path: &str) -> Vec<u8> {
    use crate::host::Manager;
    let Some(tree_uri) = crate::library_catalog::selected_library(app).and_then(|library| library.android_tree_uri) else {
        return error_body("403 Forbidden", "La ruta está fuera de las bibliotecas registradas.");
    };
    let picker = app.state::<crate::mobile_directory_picker::AndroidDirectoryPickerState>();
    match crate::filesystem::android_saf::read_library_file_bytes(picker.inner(), path, Some(&tree_uri)) {
        Some(Ok((_, bytes))) if bytes.len() as u64 <= MAX_LIBRARY_FILE_BYTES => response_with_headers(
            "200 OK",
            super::assets::mime_type(path),
            &bytes,
            &["Content-Security-Policy: sandbox"],
        ),
        Some(Ok(_)) => error_body("413 Payload Too Large", "El archivo supera el tamaño permitido."),
        _ => error_body("404 Not Found", "No existe."),
    }
}

fn serve_static(assets: Option<&dyn AssetSource>, path: &str) -> Vec<u8> {
    let Some(assets) = assets else {
        return text_response("200 OK", "Servidor Notia activo.");
    };
    let requested = if path == "/" { "index.html" } else { path.trim_start_matches('/') };
    // Unknown routes belong to the single-page application.
    match assets.get(requested).or_else(|| assets.get("index.html")) {
        Some(asset) if asset.mime_type().starts_with("text/html") => response_with_headers(
            "200 OK",
            asset.mime_type(),
            asset.bytes(),
            &[INTERFACE_CONTENT_SECURITY_POLICY],
        ),
        Some(asset) => response("200 OK", asset.mime_type(), asset.bytes()),
        None => text_response("404 Not Found", "No existe."),
    }
}

fn serve_events<S: Read + Write>(stream: PrefixedStream<S>, server: &ApiServer, session: &str, since: Option<u64>) {
    let config = WebSocketConfig {
        max_message_size: Some(MAX_EVENT_CLIENT_MESSAGE_BYTES),
        max_frame_size: Some(MAX_EVENT_CLIENT_MESSAGE_BYTES),
        ..WebSocketConfig::default()
    };
    let Ok(mut socket) = accept_with_config(stream, Some(config)) else {
        return;
    };
    let (receiver, replay) = server.hub.subscribe(since);
    for message in replay {
        if socket.send(Message::text(message)).is_err() {
            return;
        }
    }
    let mut last_ping = Instant::now();
    loop {
        if !server.session_active(session) {
            let _ = socket.close(None);
            let _ = socket.flush();
            return;
        }
        match receiver.recv_timeout(EVENT_POLL_INTERVAL) {
            Ok(message) => {
                if socket.send(Message::text(message)).is_err() {
                    return;
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        match socket.read() {
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(error) if websocket_timeout(&error) => {}
            Err(_) => return,
        }
        if last_ping.elapsed() >= EVENT_PING_INTERVAL {
            if socket.send(Message::Ping(Vec::new().into())).is_err() {
                return;
            }
            last_ping = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::assets::DirectoryAssets;
    use crate::host::{AppPaths, HostPorts};

    #[test]
    fn capabilities_leave_out_local_only_commands() {
        let value = capabilities();
        let commands = value["commands"].as_array().expect("commands");
        assert!(commands.iter().any(|command| command == "task_manager_board_view"));
        assert!(!commands.iter().any(|command| command == "start_speech_session"));
        assert!(commands.iter().any(|command| command == "speech_remote_audio"));
        assert_eq!(value["platform"], std::env::consts::OS);
    }

    #[test]
    fn library_files_are_served_only_inside_registered_libraries() {
        let root = std::env::temp_dir().join(format!("notia-file-route-{}", uuid::Uuid::new_v4()));
        let library = root.join("biblioteca");
        std::fs::create_dir_all(&library).expect("library folder");
        std::fs::write(library.join("foto.png"), b"png").expect("image");
        std::fs::write(root.join("secreto.txt"), b"no").expect("outside file");
        let app = crate::create_app(AppPaths::new(Some(root.join("data")), None), HostPorts::default());
        crate::library_catalog::add_desktop_library(&app, &library).expect("library registered");
        let request = |path: &std::path::Path| {
            let encoded: String = path
                .to_string_lossy()
                .bytes()
                .map(|byte| if byte.is_ascii_alphanumeric() { (byte as char).to_string() } else { format!("%{byte:02X}") })
                .collect();
            format!("GET /api/file?path={encoded} HTTP/1.1\r\nHost: h\r\n\r\n").into_bytes()
        };
        let served = String::from_utf8_lossy(&serve_library_file(&request(&library.join("foto.png")), &app)).into_owned();
        assert!(served.starts_with("HTTP/1.1 200"));
        assert!(served.contains("Content-Type: image/png"));
        assert!(served.contains("Content-Security-Policy: sandbox"));
        let outside = serve_library_file(&request(&root.join("secreto.txt")), &app);
        assert!(String::from_utf8_lossy(&outside).starts_with("HTTP/1.1 403"));
        let traversal = serve_library_file(&request(&library.join("..").join("secreto.txt")), &app);
        assert!(String::from_utf8_lossy(&traversal).starts_with("HTTP/1.1 403"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn interface_pages_carry_the_content_security_policy() {
        let root = std::env::temp_dir().join(format!("notia-static-csp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("assets")).expect("static folder");
        std::fs::write(root.join("index.html"), b"<html></html>").expect("index");
        std::fs::write(root.join("assets/app.js"), b"ok").expect("script");
        let assets = DirectoryAssets::new(root.clone());
        let page = String::from_utf8_lossy(&serve_static(Some(&assets), "/biblioteca")).into_owned();
        assert!(page.contains("Content-Security-Policy: default-src 'self';"));
        assert!(page.contains("frame-ancestors 'none'"));
        let script = String::from_utf8_lossy(&serve_static(Some(&assets), "/assets/app.js")).into_owned();
        assert!(!script.contains("Content-Security-Policy"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remote_invoke_refuses_local_only_and_runs_registry_commands() {
        let app = crate::create_app(AppPaths::default(), HostPorts::default());
        let server = ApiServer::new(app, Arc::new(EventHub::default()), None, ServerKind::Headless, None, None);
        let refused = invoke(br#"{"command":"start_speech_session","args":{}}"#, &server);
        assert!(String::from_utf8_lossy(&refused).starts_with("HTTP/1.1 403"));
        let missing = invoke(br#"{"command":"finance_overview"}"#, &server);
        let text = String::from_utf8_lossy(&missing);
        assert!(text.starts_with("HTTP/1.1 400"));
        assert!(text.contains("missing required key payload"));
    }

    #[test]
    fn health_reports_the_server_and_its_library() {
        let root = std::env::temp_dir().join(format!("notia-health-{}", uuid::Uuid::new_v4()));
        let app = crate::create_app(AppPaths::new(Some(root.join("data")), None), HostPorts::default());
        let server = ApiServer::new(app, Arc::new(EventHub::default()), None, ServerKind::Host, None, None);
        let text = String::from_utf8_lossy(&health(&server)).into_owned();
        assert!(text.starts_with("HTTP/1.1 200") && text.contains("\"app\":\"notia\"") && text.contains("\"mode\":\"host\""));
        let _ = std::fs::remove_dir_all(&root);
    }
}
