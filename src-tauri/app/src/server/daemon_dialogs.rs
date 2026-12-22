//! The pickers of the desktop daemon. The daemon has no window of its own:
//! when a command asks for a folder or a file, the request goes to the
//! window connected to it (event `daemon-dialog`), which shows its native
//! picker and answers through `POST /api/daemon/dialog`. Title and filters
//! stay with the command that asks; the window only draws the dialog.
//!
//! On Android, with the backend in its own process (`android_process`),
//! the calls of the native plugins that need the screen (the folder picker,
//! the fingerprint, permissions, opening the browser, the clipboard) travel
//! the same way: event `daemon-native`, answer `POST /api/daemon/native`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value};

use super::events::EventHub;
use crate::host::dialog::{DialogFilter, DialogPort, FilePath};
use crate::host::EventSink;

/// Event the window answers with its native picker.
pub(crate) const DIALOG_EVENT: &str = "daemon-dialog";
/// Event the window answers by running a call of its native plugin.
pub(crate) const NATIVE_EVENT: &str = "daemon-native";
/// How long a picker may stay open before the daemon takes it as cancelled
/// (the window was closed while it was open).
const ANSWER_WAIT: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(crate) struct RelayDialogs {
    hub: OnceLock<Arc<EventHub>>,
    next_id: AtomicU64,
    pending: Mutex<HashMap<u64, Sender<Option<PathBuf>>>>,
    native: Mutex<HashMap<u64, Sender<Result<Value, String>>>>,
}

impl RelayDialogs {
    /// The hub the window listens on; known once the app is created.
    pub(crate) fn attach(&self, hub: Arc<EventHub>) {
        let _ = self.hub.set(hub);
    }

    /// The window's answer: the chosen path, or none when the person
    /// cancelled. False when no picker with that id is waiting.
    pub(crate) fn answer(&self, id: u64, path: Option<PathBuf>) -> bool {
        let sender = self.pending.lock().ok().and_then(|mut pending| pending.remove(&id));
        sender.is_some_and(|sender| sender.send(path).is_ok())
    }

    /// The window's answer to a native call. False when no call with that
    /// id is waiting.
    pub(crate) fn answer_native(&self, id: u64, result: Result<Value, String>) -> bool {
        let sender = self.native.lock().ok().and_then(|mut native| native.remove(&id));
        sender.is_some_and(|sender| sender.send(result).is_ok())
    }

    /// Runs `command` of the window's native plugin `class` and waits for
    /// its answer. Without a window, or when it never answers, an error.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn ask_native(&self, class: &str, command: &str, payload: Value) -> Result<Value, String> {
        let unavailable = || "Abrí Notia para completar esta acción.".to_string();
        let hub = self.hub.get().ok_or_else(unavailable)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (sender, receiver) = channel();
        self.native.lock().map_err(|_| unavailable())?.insert(id, sender);
        let asked = hub.emit(NATIVE_EVENT, json!({ "id": id, "plugin": class, "command": command, "payload": payload }));
        // No window listens (the backend runs alone): fail now, not in minutes.
        let listened = asked.is_ok() && hub.has_subscribers();
        let answer = listened.then(|| receiver.recv_timeout(ANSWER_WAIT).ok()).flatten();
        if let Ok(mut native) = self.native.lock() {
            native.remove(&id);
        }
        answer.unwrap_or_else(|| Err(unavailable()))
    }

    fn ask(&self, kind: &str, title: Option<&str>, filters: &[DialogFilter]) -> Option<FilePath> {
        let hub = self.hub.get()?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (sender, receiver) = channel();
        self.pending.lock().ok()?.insert(id, sender);
        let filters: Vec<Value> = filters
            .iter()
            .map(|filter| json!({ "name": filter.name, "extensions": filter.extensions }))
            .collect();
        let asked = hub.emit(DIALOG_EVENT, json!({ "id": id, "kind": kind, "title": title, "filters": filters }));
        // No window listens: nobody would show the picker.
        let listened = asked.is_ok() && hub.has_subscribers();
        let answer = listened.then(|| receiver.recv_timeout(ANSWER_WAIT).ok()).flatten().flatten();
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&id);
        }
        answer.map(FilePath::Path)
    }
}

impl DialogPort for RelayDialogs {
    fn pick_folder(&self, title: Option<&str>) -> Option<FilePath> {
        self.ask("folder", title, &[])
    }

    fn pick_file(&self, title: Option<&str>, filters: &[DialogFilter]) -> Option<FilePath> {
        self.ask("file", title, filters)
    }
}

/// Body of `POST /api/daemon/dialog`: `{ id, path }`, `path` null when the
/// person cancelled. Only absolute paths are taken.
pub(crate) fn parse_answer(body: &[u8]) -> Option<(u64, Option<PathBuf>)> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let id = value.get("id")?.as_u64()?;
    let path = match value.get("path") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let path = PathBuf::from(text);
            if !path.is_absolute() {
                return None;
            }
            Some(path)
        }
        Some(_) => return None,
    };
    Some((id, path))
}

/// Body of `POST /api/daemon/native`: `{ id, result }` or `{ id, error }`.
pub(crate) fn parse_native_answer(body: &[u8]) -> Option<(u64, Result<Value, String>)> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let id = value.get("id")?.as_u64()?;
    let result = match value.get("error") {
        Some(Value::String(error)) => Err(error.clone()),
        Some(Value::Null) | None => Ok(value.get("result").cloned().unwrap_or(Value::Null)),
        Some(_) => return None,
    };
    Some((id, result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_runs_the_native_call_the_backend_asked_for() {
        let dialogs = Arc::new(RelayDialogs::default());
        let hub = Arc::new(EventHub::default());
        dialogs.attach(hub.clone());
        let (events, _) = hub.subscribe(None);
        let asking = dialogs.clone();
        let call = std::thread::spawn(move || asking.ask_native("DirectoryPickerPlugin", "pickDirectoryTree", json!({})));
        let event: Value = serde_json::from_str(&events.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
        assert_eq!(event["event"], NATIVE_EVENT);
        assert_eq!(event["payload"]["plugin"], "DirectoryPickerPlugin");
        assert_eq!(event["payload"]["command"], "pickDirectoryTree");
        let id = event["payload"]["id"].as_u64().unwrap();
        let (answered, result) = parse_native_answer(format!(r#"{{"id":{id},"result":{{"uri":"content://x/tree/y"}}}}"#).as_bytes()).unwrap();
        assert!(dialogs.answer_native(answered, result));
        assert_eq!(call.join().unwrap().unwrap()["uri"], "content://x/tree/y");
        assert!(!dialogs.answer_native(id, Ok(Value::Null)), "answered once");
        assert_eq!(parse_native_answer(br#"{"id":4,"error":"No"}"#), Some((4, Err("No".into()))));
        assert_eq!(parse_native_answer(br#"{"error":"No"}"#), None);
        assert!(RelayDialogs::default().ask_native("BiometricPlugin", "unlock", json!({})).is_err(), "no hub");
        let alone = RelayDialogs::default();
        alone.attach(Arc::new(EventHub::default()));
        let started = std::time::Instant::now();
        assert!(alone.ask_native("ContinuityPlugin", "askNotifications", json!({})).is_err(), "no window listens");
        assert!(alone.pick_folder(None).is_none());
        assert!(started.elapsed() < Duration::from_secs(2), "without a window it does not wait");
    }

    #[test]
    fn the_window_answers_the_picker_the_daemon_asked_for() {
        let dialogs = Arc::new(RelayDialogs::default());
        let hub = Arc::new(EventHub::default());
        dialogs.attach(hub.clone());
        let (events, _) = hub.subscribe(None);
        let asking = dialogs.clone();
        let picker = std::thread::spawn(move || {
            asking.pick_file(Some("Importar"), &[DialogFilter { name: "CSV".into(), extensions: vec!["csv".into()] }])
        });
        let event: Value = serde_json::from_str(&events.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
        assert_eq!(event["event"], DIALOG_EVENT);
        assert_eq!(event["payload"]["kind"], "file");
        assert_eq!(event["payload"]["filters"][0]["extensions"][0], "csv");
        let id = event["payload"]["id"].as_u64().unwrap();
        let chosen = std::env::temp_dir().join("vault.csv");
        assert!(dialogs.answer(id, Some(chosen.clone())));
        let picked = picker.join().unwrap().and_then(|path| path.into_path().ok());
        assert_eq!(picked, Some(chosen));
        // A second answer to the same picker is refused.
        assert!(!dialogs.answer(id, None));
    }

    #[test]
    fn a_cancelled_picker_and_a_relative_path_give_nothing() {
        assert_eq!(parse_answer(br#"{"id":3,"path":null}"#), Some((3, None)));
        assert_eq!(parse_answer(br#"{"id":3,"path":"relative/dir"}"#), None);
        assert_eq!(parse_answer(br#"{"path":"/x"}"#), None);
    }

    #[test]
    fn without_a_window_the_picker_is_cancelled() {
        assert!(RelayDialogs::default().pick_folder(None).is_none());
    }
}
