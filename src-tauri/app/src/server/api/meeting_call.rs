//! Routes of the NotIA Chrome extension (`chrome-ext/notia`), only in Host
//! mode, from this computer or the same local network and without a sign-in
//! (`extension::admit`): during a Microsoft Teams call it reports who is
//! speaking, and Meeting keeps it with the recording in progress
//! (`meeting::add_call_speech`) to name the live lines and, at the end, the
//! speakers.
//!
//! - `POST /api/meeting-call/status` → `{ recording, meetingId?, title?,
//!   library? }`.
//! - `POST /api/meeting-call/speech` `{ meetingId, sentAt?, speech: [{ name,
//!   startedAt, endedAt }] }` (Unix ms of the extension's computer) →
//!   `{ recording }`; ignored when that meeting is no longer being recorded.
//!   `sentAt` is the extension's clock when it sent the batch: the moments
//!   move by the difference with this computer's clock, so another computer
//!   of the network with its clock off still marks the right moment.

use serde::Deserialize;
use serde_json::Value;

use super::super::http::{http_body, json_response};
use super::error_body;
use super::extension::admit;
use super::ApiServer;
use crate::meeting::CallSpeechInput;

/// Intervals one request may carry.
const MAX_SPEECH_PER_REQUEST: usize = 200;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpeechItem {
    name: String,
    started_at: u64,
    ended_at: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpeechPayload {
    meeting_id: String,
    #[serde(default)]
    sent_at: Option<u64>,
    speech: Vec<SpeechItem>,
}

/// `unix_ms` of the extension's clock on this computer's clock, given when
/// the extension sent it (`sent_at`, its clock) and when it arrived (`now`,
/// this one). Without `sent_at` the clocks are taken as equal.
fn on_host_clock(unix_ms: u64, sent_at: Option<u64>, now: u64) -> u64 {
    match sent_at {
        Some(sent_at) => (i128::from(unix_ms) + i128::from(now) - i128::from(sent_at)).clamp(0, i128::from(u64::MAX)) as u64,
        None => unix_ms,
    }
}

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

fn not_recording() -> Value {
    serde_json::json!({ "recording": false })
}

pub(super) fn route(request: &[u8], method: &str, path: &str, server: &ApiServer, peer: &str) -> Vec<u8> {
    if let Err(answer) = admit(request, method, server, peer, "meeting-call") {
        return answer;
    }
    match path {
        "/api/meeting-call/status" => json_response("200 OK", status(server)),
        "/api/meeting-call/speech" => speech(server, http_body(request)),
        _ => error_body("404 Not Found", "No existe."),
    }
}

fn status(server: &ApiServer) -> Value {
    let library = crate::library_catalog::selected_library(&server.app).map(|library| library.name);
    match crate::meeting::live_meeting(&server.app) {
        Some((id, title)) => serde_json::json!({ "recording": true, "meetingId": id, "title": title, "library": library }),
        None => serde_json::json!({ "recording": false, "library": library }),
    }
}

fn speech(server: &ApiServer, body: &[u8]) -> Vec<u8> {
    let Ok(payload) = serde_json::from_slice::<SpeechPayload>(body) else {
        return error_body("400 Bad Request", "Solicitud inválida.");
    };
    if payload.speech.len() > MAX_SPEECH_PER_REQUEST {
        return error_body("413 Payload Too Large", "Demasiados turnos en un solo envío.");
    }
    let recording = crate::meeting::live_meeting(&server.app).is_some_and(|(id, _)| id == payload.meeting_id);
    if !recording {
        return json_response("200 OK", not_recording());
    }
    let now = now_unix_ms();
    let sent_at = payload.sent_at;
    let speech: Vec<CallSpeechInput> = payload
        .speech
        .into_iter()
        .map(|item| CallSpeechInput {
            name: item.name,
            start_unix_ms: on_host_clock(item.started_at, sent_at, now),
            end_unix_ms: on_host_clock(item.ended_at, sent_at, now),
        })
        .collect();
    match crate::meeting::add_call_speech(&server.app, &payload.meeting_id, &speech) {
        Ok(()) => json_response("200 OK", serde_json::json!({ "recording": true })),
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
    const LAN_PEER: &str = "10.0.0.25";

    fn call(server: &ApiServer, path: &str, origin: &str, peer: &str, body: Value) -> (String, Value) {
        let body = body.to_string();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: 10.0.0.2:52480\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let text = String::from_utf8_lossy(&route(request.as_bytes(), "POST", path, server, peer)).into_owned();
        let status = text.lines().next().unwrap_or_default().to_string();
        let json = text.split_once("\r\n\r\n").and_then(|(_, body)| serde_json::from_str(body).ok()).unwrap_or(Value::Null);
        (status, json)
    }

    #[test]
    fn the_call_extension_of_the_local_network_learns_whether_a_recording_runs_without_signing_in() {
        let (app, _, root) = app_with_owner("contraseña-del-owner");
        let server = ApiServer::new(app, Arc::new(EventHub::default()), None, ServerKind::Host, None, None);

        let (status, _) = call(&server, "/api/meeting-call/status", "https://teams.microsoft.com", LAN_PEER, Value::Null);
        assert!(status.contains("403"), "a web page cannot call it: {status}");
        let (status, _) = call(&server, "/api/meeting-call/status", EXTENSION, "8.8.8.8", Value::Null);
        assert!(status.contains("403"), "a public address cannot call it: {status}");

        let (status, body) = call(&server, "/api/meeting-call/status", EXTENSION, LAN_PEER, Value::Null);
        assert!(status.contains("200"), "{status}");
        assert_eq!(body["recording"], false);
        let speech = serde_json::json!({ "meetingId": "m1", "speech": [{ "name": "Ana", "startedAt": 1, "endedAt": 2 }] });
        let (status, body) = call(&server, "/api/meeting-call/speech", EXTENSION, "127.0.0.1", speech);
        assert!(status.contains("200") && body["recording"] == false, "nothing to mark without a recording: {body}");
        let (status, _) = call(&server, "/api/meeting-call/speech", EXTENSION, LAN_PEER, serde_json::json!({ "speech": 3 }));
        assert!(status.contains("400"), "{status}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_moments_of_another_computer_move_to_the_clock_of_this_one() {
        // The extension's clock is 5 s behind: what it says happened at 10 000
        // happened at 15 000 here.
        assert_eq!(on_host_clock(10_000, Some(12_000), 17_000), 15_000);
        // 3 s ahead.
        assert_eq!(on_host_clock(10_000, Some(12_000), 9_000), 7_000);
        assert_eq!(on_host_clock(10_000, None, 99_000), 10_000);
        assert_eq!(on_host_clock(1_000, Some(50_000), 2_000), 0);
    }

    /// Serves a Host on port 52499 (HTTPS, and plain HTTP to this computer
    /// and the local network) recording a meeting without audio, for driving
    /// the real NotIA extension in Chrome; prints what the call reported when
    /// the file named by `NOTIA_BROWSER_PROBE_STOP` appears (or after ten
    /// minutes).
    #[test]
    #[ignore]
    fn serves_a_recording_host_for_the_call_probe() {
        let (app, _, root) = app_with_owner("contraseña-del-owner");
        let meeting_id = crate::meeting::probe::begin(&app);
        let tls = crate::server::tls::server_config(&root.join("tls")).expect("certificate");
        let listener = std::net::TcpListener::bind("0.0.0.0:52499").expect("port 52499");
        let server = Arc::new(ApiServer::new(app.clone(), Arc::new(EventHub::default()), None, ServerKind::Host, None, None));
        let stop = server.stop.clone();
        let serving = std::thread::spawn(move || super::super::run(listener, server, tls));
        println!("probe host recording {meeting_id} on port 52499");
        let flag = std::env::var("NOTIA_BROWSER_PROBE_STOP").map(std::path::PathBuf::from).ok();
        let started = std::time::Instant::now();
        while started.elapsed() < std::time::Duration::from_secs(600) && !flag.as_ref().is_some_and(|flag| flag.exists()) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        println!("CALL_SPEECH {}", serde_json::to_string(&crate::meeting::probe::call_speech(&app)).expect("json"));
        stop.stop();
        let _ = serving.join();
        let _ = std::fs::remove_dir_all(root);
    }
}
