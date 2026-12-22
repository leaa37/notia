//! The backend of Android in its own process (`:notia_backend`), when
//! «Backend en un proceso aparte» is on.
//!
//! A Kotlin `Service` of that process starts the application through JNI
//! (`src-tauri/src/android_backend.rs`) and serves it on 127.0.0.1 like the
//! desktop daemon (`daemon::serve_with`, `ServerKind::Local`, token in
//! `daemon.json`). The window's process only draws: its WebView reaches the
//! backend with the remote transport, as a desktop window reaches its
//! daemon. Closing or recreating the window never touches the databases,
//! the sync or a transcription.
//!
//! The native plugins answer in the backend's process through JNI
//! ([`NativeCalls`]), except the calls that need the screen: those run in
//! the window's process ([`needs_window`], relayed by `daemon_dialogs`).
// Only Android builds it into a process; the routing is tested everywhere.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use std::sync::Arc;

use serde_json::Value;

use super::daemon_dialogs::RelayDialogs;
use crate::host::plugin::{AndroidPluginRegistrar, MobileFuture, MobilePlugin, PluginHandle};

/// The Kotlin side of the backend's process: runs `command` of the plugin
/// `class` (`com.gabriel.notia.<class>`) and returns its answer.
pub trait NativeCalls: Send + Sync {
    fn call(&self, class: &str, command: &str, payload: Value) -> Result<Value, String>;
}

/// Calls that need an activity on screen: a picker, a prompt, a permission
/// dialog, opening the browser or writing the clipboard (Android only lets
/// the app in the foreground do it). They run in the window's process.
pub(crate) fn needs_window(class: &str, command: &str) -> bool {
    match class {
        // The prompt is a dialog of the activity; the keys are the app's.
        "BiometricPlugin" => true,
        "DirectoryPickerPlugin" => command == "pickDirectoryTree",
        "SpeechPermissionPlugin" => matches!(command, "checkPermissions" | "requestPermissions"),
        // The location itself and its notification work without a screen.
        "LocationPlugin" => command == "requestPermissions",
        "ContinuityPlugin" => matches!(command, "openUrl" | "copySecret" | "askNotifications"),
        _ => false,
    }
}

/// A native plugin of the backend's process.
struct ProcessPlugin {
    class: String,
    native: Arc<dyn NativeCalls>,
    window: Arc<RelayDialogs>,
}

impl MobilePlugin for ProcessPlugin {
    fn run(&self, command: &str, payload: Value) -> Result<Value, String> {
        if needs_window(&self.class, command) {
            self.window.ask_native(&self.class, command, payload)
        } else {
            self.native.call(&self.class, command, payload)
        }
    }

    fn run_async(&self, command: String, payload: Value) -> MobileFuture {
        let plugin = ProcessPlugin { class: self.class.clone(), native: Arc::clone(&self.native), window: Arc::clone(&self.window) };
        Box::pin(async move {
            crate::host::async_runtime::spawn_blocking(move || plugin.run(&command, payload))
                .await
                .unwrap_or_else(|_| Err("La llamada nativa falló.".to_string()))
        })
    }
}

/// The registrar the startup hooks of the backend's process receive.
pub(crate) fn registrar(native: Arc<dyn NativeCalls>, window: Arc<RelayDialogs>) -> AndroidPluginRegistrar {
    Box::new(move |package: &str, class: &str| {
        if package != "com.gabriel.notia" || class.is_empty() || !class.chars().all(|character| character.is_ascii_alphanumeric()) {
            return Err(format!("Plugin nativo desconocido: {class}"));
        }
        Ok(PluginHandle::new(Arc::new(ProcessPlugin {
            class: class.to_string(),
            native: Arc::clone(&native),
            window: Arc::clone(&window),
        })))
    })
}

/// Runs the backend of the process until the window asks it to stop
/// (`POST /api/daemon/stop`, when the option was turned off).
pub fn serve(data_dir: std::path::PathBuf, resource_dir: Option<std::path::PathBuf>, native: Arc<dyn NativeCalls>) -> Result<(), String> {
    super::daemon::serve_with(
        data_dir,
        resource_dir,
        move |window| Some(registrar(Arc::clone(&native), window)),
        |app| {
            let _ = APPLICATION.set(app.clone());
        },
    )
}

/// The application of this process, once it started.
static APPLICATION: std::sync::OnceLock<crate::host::AppContext> = std::sync::OnceLock::new();

/// How long a periodic sync waits for a backend that is still starting.
const START_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// One sync of a copy with its host, for Android's periodic work
/// (WorkManager wakes this process with the window closed). Whether it
/// finished; a host or a device without a host has nothing to do (true).
pub fn sync_once() -> bool {
    let deadline = std::time::Instant::now() + START_WAIT;
    let app = loop {
        if let Some(app) = APPLICATION.get() {
            break app.clone();
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        // The process was just started by the work: its backend is opening.
        std::thread::park_timeout(std::time::Duration::from_millis(200));
    };
    if !crate::connection::is_client(&app) {
        return true;
    }
    crate::host_client::wake(&app);
    // A thread of its own: what the sync brings must not count as a local
    // change (`sync_signal` mutes the thread).
    std::thread::Builder::new()
        .name("notia-periodic-sync".into())
        .spawn(move || {
            crate::host::threads::lower_priority();
            crate::sync_signal::mute_this_thread();
            // The location of the phone, if it shares it and one is due,
            // then the sync.
            let synced = crate::host::async_runtime::block_on(async {
                crate::device_location::report_if_due(&app).await;
                crate::host_mirror::sync(&app).await
            });
            match synced {
                Ok(_) => true,
                Err(error) => {
                    log::info!("[notia:process] the periodic sync did not finish: {:?}", error.code);
                    false
                }
            }
        })
        .ok()
        .and_then(|thread| thread.join().ok())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorded(Mutex<Vec<String>>);

    impl NativeCalls for Recorded {
        fn call(&self, class: &str, command: &str, _payload: Value) -> Result<Value, String> {
            self.0.lock().unwrap().push(format!("{class}.{command}"));
            Ok(serde_json::json!({ "ok": true }))
        }
    }

    #[test]
    fn storage_runs_here_and_the_screen_asks_the_window() {
        assert!(!needs_window("DirectoryPickerPlugin", "readFile"));
        assert!(needs_window("DirectoryPickerPlugin", "pickDirectoryTree"));
        assert!(needs_window("BiometricPlugin", "status"));
        assert!(needs_window("ContinuityPlugin", "copySecret"));
        assert!(!needs_window("ContinuityPlugin", "beginWork"));
        assert!(!needs_window("LibraryDatabasePlugin", "query"));
        assert!(needs_window("LocationPlugin", "requestPermissions"));
        assert!(!needs_window("LocationPlugin", "currentLocation"));

        let native = Arc::new(Recorded::default());
        let register = registrar(native.clone(), Arc::new(RelayDialogs::default()));
        assert!(register("com.other", "DirectoryPickerPlugin").is_err());
        assert!(register("com.gabriel.notia", "../Plugin").is_err());
        let picker = register("com.gabriel.notia", "DirectoryPickerPlugin").expect("plugin");
        let answer: Value = picker.run_mobile_plugin("readFile", serde_json::json!({ "uri": "content://a/document/b" })).expect("read");
        assert_eq!(answer["ok"], true);
        // Without a window the picker cannot open, and never reaches JNI.
        assert!(picker.run_mobile_plugin::<Value>("pickDirectoryTree", serde_json::json!({})).is_err());
        assert_eq!(*native.0.lock().unwrap(), vec!["DirectoryPickerPlugin.readFile".to_string()]);
    }
}
