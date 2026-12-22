//! Routes of the ColdPass Chrome extension (`chrome-ext/coldpass`), only in
//! Host mode, from this computer or the same local network and without a
//! sign-in (`extension::admit`). They use the vault of the library the host
//! shows while its Owner is signed in to Notia there (`coldpass::browser`).
//!
//! - `POST /api/browser/status` → `{ library, unlocked }`.
//! - `POST /api/browser/credentials` `{ pageUrl }` → `{ credentials }`.
//! - `POST /api/browser/offer` `{ pageUrl, username, password }` →
//!   `{ offer }`: whether to ask the person to save that sign-in.
//! - `POST /api/browser/save` `{ pageUrl, username, password }` → `{ ok }`.
//! - `POST /api/browser/generate` → `{ password }`.
//!
//! While nobody is signed in on the host the vault routes answer
//! `423 Locked`. `pageUrl` is the address Chrome reports for the frame the
//! extension is in, and Rust decides which credentials belong there.

use serde_json::Value;

use super::super::http::{http_body, json_response};
use super::error_body;
use super::extension::admit;
use super::ApiServer;
use crate::coldpass::browser;

fn signed_out() -> Vec<u8> {
    error_body("423 Locked", "Iniciá sesión con el Owner en Notia, en la computadora host, para usar ColdPass.")
}

pub(super) fn route(request: &[u8], method: &str, path: &str, server: &ApiServer, peer: &str) -> Vec<u8> {
    if let Err(answer) = admit(request, method, server, peer, "browser") {
        return answer;
    }
    let input = serde_json::from_slice::<Value>(http_body(request)).unwrap_or(Value::Null);
    let text = |key: &str| input.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let app = &server.app;
    let result = match path {
        "/api/browser/status" => return json_response("200 OK", serde_json::json!(browser::status(app))),
        "/api/browser/generate" => browser::generate().map(|password| Some(serde_json::json!({ "password": password }))),
        "/api/browser/credentials" => browser::credentials(app, &text("pageUrl"))
            .map(|found| found.map(|credentials| serde_json::json!({ "credentials": credentials }))),
        "/api/browser/offer" => browser::offers_saving(app, &text("pageUrl"), &text("username"), &text("password"))
            .map(|offer| offer.map(|offer| serde_json::json!({ "offer": offer }))),
        "/api/browser/save" => browser::save(app, &text("pageUrl"), &text("username"), &text("password"))
            .map(|saved| saved.map(|()| serde_json::json!({ "ok": true }))),
        _ => return error_body("404 Not Found", "No existe."),
    };
    match result {
        Ok(Some(value)) => json_response("200 OK", value),
        Ok(None) => signed_out(),
        Err(error) => error_body("400 Bad Request", &error.message),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::coldpass::test_support::app_with_owner;
    use crate::server::api::ServerKind;
    use crate::server::events::EventHub;

    const EXTENSION: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";
    const LAN_PEER: &str = "192.168.1.30";

    fn post(path: &str, origin: &str, body: &Value) -> Vec<u8> {
        let body = body.to_string();
        format!(
            "POST {path} HTTP/1.1\r\nHost: 192.168.1.10:52480\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    /// The status line and the body.
    fn call(server: &ApiServer, path: &str, origin: &str, peer: &str, body: Value) -> (String, Value) {
        let raw = route(&post(path, origin, &body), "POST", path, server, peer);
        let text = String::from_utf8_lossy(&raw).into_owned();
        let status = text.lines().next().unwrap_or_default().to_string();
        let json = text
            .split_once("\r\n\r\n")
            .and_then(|(_, body)| serde_json::from_str(body).ok())
            .unwrap_or(Value::Null);
        (status, json)
    }

    #[test]
    fn the_extension_of_the_local_network_fills_offers_saves_and_generates_without_signing_in() {
        let (app, library_id, root) = app_with_owner("contraseña-del-owner");
        let server = ApiServer::new(app.clone(), Arc::new(EventHub::default()), None, ServerKind::Host, None, None);
        let page = serde_json::json!({ "pageUrl": "https://accounts.ejemplo.com/login", "username": "ana", "password": "secreta" });

        let (status, _) = call(&server, "/api/browser/credentials", "https://evil.example", LAN_PEER, page.clone());
        assert!(status.contains("403"), "a web page cannot call it: {status}");
        let (status, _) = call(&server, "/api/browser/credentials", EXTENSION, "203.0.113.9", page.clone());
        assert!(status.contains("403"), "a public address cannot call it: {status}");

        let (status, body) = call(&server, "/api/browser/status", EXTENSION, LAN_PEER, Value::Null);
        assert!(status.contains("200"), "{status}");
        assert_eq!(body["unlocked"], true);
        let (_, body) = call(&server, "/api/browser/credentials", EXTENSION, LAN_PEER, page.clone());
        assert_eq!(body["credentials"], serde_json::json!([]));
        let (_, body) = call(&server, "/api/browser/offer", EXTENSION, "127.0.0.1", page.clone());
        assert_eq!(body["offer"], true);
        let (status, _) = call(&server, "/api/browser/save", EXTENSION, LAN_PEER, page.clone());
        assert!(status.contains("200"), "{status}");
        let (_, body) = call(&server, "/api/browser/credentials", EXTENSION, LAN_PEER, page.clone());
        let first = &body["credentials"][0];
        assert_eq!((first["username"].as_str(), first["password"].as_str()), (Some("ana"), Some("secreta")));
        let (_, body) = call(&server, "/api/browser/offer", EXTENSION, LAN_PEER, page.clone());
        assert_eq!(body["offer"], false);
        let (_, body) = call(&server, "/api/browser/generate", EXTENSION, LAN_PEER, Value::Null);
        assert_eq!(body["password"].as_str().map(|password| password.chars().count()), Some(20));

        // With the Owner signed out of Notia on the host the vault is closed.
        let logout = serde_json::from_value(serde_json::json!({ "libraryId": library_id })).expect("payload");
        crate::app_auth::app_auth_logout(&app, logout).expect("sign out");
        let (_, body) = call(&server, "/api/browser/status", EXTENSION, LAN_PEER, Value::Null);
        assert_eq!(body["unlocked"], false);
        let (status, _) = call(&server, "/api/browser/credentials", EXTENSION, LAN_PEER, page);
        assert!(status.contains("423"), "{status}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Serves a Host on https://127.0.0.1:52499 (and plain HTTP to this
    /// computer and the local network; Owner «owner» signed in, one
    /// credential «ana» for http://localhost) for driving the real extension
    /// in Chrome; stops when the file named by `NOTIA_BROWSER_PROBE_STOP`
    /// appears or after ten minutes.
    #[test]
    #[ignore]
    fn serves_a_host_for_the_extension_probe() {
        let (app, _, root) = app_with_owner("contraseña-del-owner");
        browser::save(&app, "http://localhost:8765/login.html", "ana", "secreta-1").expect("seed").expect("signed in");
        let tls = crate::server::tls::server_config(&root.join("tls")).expect("certificate");
        let listener = std::net::TcpListener::bind("0.0.0.0:52499").expect("port 52499");
        let server = Arc::new(ApiServer::new(app, Arc::new(EventHub::default()), None, ServerKind::Host, None, None));
        let stop = server.stop.clone();
        let serving = std::thread::spawn(move || super::super::run(listener, server, tls));
        println!("probe host ready on port 52499");
        let flag = std::env::var("NOTIA_BROWSER_PROBE_STOP").map(std::path::PathBuf::from).ok();
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(600) && !flag.as_ref().is_some_and(|flag| flag.exists()) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        stop.stop();
        let _ = serving.join();
        let _ = std::fs::remove_dir_all(root);
    }
}
