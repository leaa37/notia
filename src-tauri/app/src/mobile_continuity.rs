use crate::host::{
    plugin::{Builder as PluginBuilder, TauriPlugin},
    Manager, Wry,
};

#[cfg(target_os = "android")]
use serde::Deserialize;
#[cfg(target_os = "android")]
use std::sync::Mutex;
#[cfg(target_os = "android")]
use crate::host::plugin::PluginHandle;

/// Rust-side handle for the Android foreground continuity plugin.
///
/// The WebView starts/ends "work" around long operations (speech capture,
/// AI requests, Telegram processing) so the OS keeps the process alive while
/// the activity is hidden. Failures degrade gracefully: continuity is a best
/// effort guarantee, never a blocker for the operation itself.
pub struct ContinuityState {
    #[cfg(target_os = "android")]
    handle: Mutex<Option<PluginHandle<Wry>>>,
}

impl ContinuityState {
    #[cfg(target_os = "android")]
    fn with_handle(handle: PluginHandle<Wry>) -> Self {
        Self {
            handle: Mutex::new(Some(handle)),
        }
    }

    #[cfg(target_os = "android")]
    fn unavailable() -> Self {
        Self {
            handle: Mutex::new(None),
        }
    }

    #[cfg(not(target_os = "android"))]
    fn empty() -> Self {
        Self {}
    }
}

#[cfg(target_os = "android")]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContinuityResponse {
    ok: bool,
    #[serde(default)]
    active_work: Option<i64>,
    #[serde(default)]
    error: Option<String>,
}

/// Declares a long operation to Android. `work_kind` is `microphone` for
/// speech capture or `dataSync` for network/AI work.
#[cfg(target_os = "android")]
fn run_continuity(
    state: &ContinuityState,
    command: &str,
    work_kind: Option<&str>,
) -> Result<bool, String> {
    let guard = state
        .handle
        .lock()
        .map_err(|_| "No se pudo acceder al servicio de continuidad.".to_string())?;
    let Some(handle) = guard.as_ref() else {
        return Ok(false);
    };
    let payload = serde_json::json!({ "workKind": work_kind.unwrap_or("dataSync") });
    let response = handle
        .run_mobile_plugin::<ContinuityResponse>(command, payload)
        .map_err(|error| {
            format!("No se pudo gestionar la continuidad en segundo plano: {error}")
        })?;
    if !response.ok {
        log::warn!(
            "[notia:continuity] {} reported an error: {}",
            command,
            response.error.unwrap_or_else(|| "sin detalle".to_string())
        );
    }
    Ok(response.ok)
}

#[cfg(target_os = "android")]
pub fn begin_android_work(state: &ContinuityState, work_kind: Option<&str>) -> bool {
    run_continuity(state, "beginWork", work_kind).unwrap_or(false)
}

#[cfg(target_os = "android")]
pub fn end_android_work(state: &ContinuityState) -> bool {
    run_continuity(state, "endWork", None).unwrap_or(false)
}

/// Opens an https address in the device's browser.
#[cfg(target_os = "android")]
pub fn open_android_url(state: &ContinuityState, url: &str) -> Result<(), String> {
    let guard = state
        .handle
        .lock()
        .map_err(|_| "No se pudo abrir el navegador.".to_string())?;
    let handle = guard.as_ref().ok_or_else(|| "No se pudo abrir el navegador.".to_string())?;
    let response = handle
        .run_mobile_plugin::<ContinuityResponse>("openUrl", serde_json::json!({ "url": url }))
        .map_err(|_| "No se pudo abrir el navegador.".to_string())?;
    if response.ok {
        Ok(())
    } else {
        Err(response.error.unwrap_or_else(|| "No se pudo abrir el navegador.".to_string()))
    }
}

/// Copies a secret marked as sensitive; Android clears it after
/// `clear_after_ms` if the clipboard still holds it.
#[cfg(target_os = "android")]
pub fn copy_android_secret(state: &ContinuityState, text: &str, clear_after_ms: u64) -> Result<(), String> {
    let failed = || "No se pudo copiar al portapapeles.".to_string();
    let guard = state.handle.lock().map_err(|_| failed())?;
    let handle = guard.as_ref().ok_or_else(failed)?;
    let response = handle
        .run_mobile_plugin::<ContinuityResponse>(
            "copySecret",
            serde_json::json!({ "text": text, "clearAfterMs": clear_after_ms }),
        )
        .map_err(|_| failed())?;
    if response.ok {
        Ok(())
    } else {
        Err(response.error.unwrap_or_else(failed))
    }
}

/// Shows, or updates, the fixed notification with the state of a client's
/// link with its host. `kind` picks its icon.
#[cfg(target_os = "android")]
pub fn show_android_connection_status(state: &ContinuityState, kind: &str, title: &str, text: &str) -> bool {
    let payload = serde_json::json!({ "kind": kind, "title": title, "text": text });
    // The permission dialog needs the screen: with the backend in its own
    // process this call runs in the window (`android_process`). Once per
    // process; in the window's own process it is the same plugin.
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // Asked again later if no window was there to show it.
    if !ASKED.load(std::sync::atomic::Ordering::SeqCst) && run_connection_status(state, "askNotifications", serde_json::json!({})) {
        ASKED.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    run_connection_status(state, "showConnectionStatus", payload)
}

/// Removes the notification of the link with the host.
#[cfg(target_os = "android")]
pub fn clear_android_connection_status(state: &ContinuityState) -> bool {
    run_connection_status(state, "clearConnectionStatus", serde_json::json!({}))
}

#[cfg(target_os = "android")]
fn run_connection_status(state: &ContinuityState, command: &str, payload: serde_json::Value) -> bool {
    let Ok(guard) = state.handle.lock() else {
        return false;
    };
    let Some(handle) = guard.as_ref() else {
        return false;
    };
    match handle.run_mobile_plugin::<ContinuityResponse>(command, payload) {
        Ok(response) => response.ok,
        Err(_) => {
            log::warn!("[notia:continuity] {command} failed");
            false
        }
    }
}

/// Asks the plugin to report the system's events (network, front and back,
/// memory) through a channel; each one goes to `app_lifecycle`. A recreated
/// activity asks again, from its own plugin.
#[cfg(target_os = "android")]
fn watch_system(app: &crate::host::AppHandle) {
    static CHANNEL: Mutex<Option<crate::host::ipc::Channel<serde_json::Value>>> = Mutex::new(None);
    let receiver = app.clone();
    let channel = crate::host::ipc::Channel::new(move |body| {
        let crate::host::ipc::InvokeResponseBody::Json(text) = body else {
            return Ok(());
        };
        let Ok(message) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Ok(());
        };
        let app = receiver.clone();
        // Never on the plugin's thread: the decisions may touch the network.
        let _ = std::thread::Builder::new().name("notia-system-event".into()).spawn(move || system_event(&app, &message));
        Ok(())
    });
    let Some(state) = app.try_state::<ContinuityState>() else {
        return;
    };
    let payload = serde_json::json!({ "onEvent": serde_json::to_value(&channel).unwrap_or(serde_json::Value::Null) });
    *CHANNEL.lock().unwrap_or_else(|error| error.into_inner()) = Some(channel);
    let watched = state
        .handle
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|handle| handle.run_mobile_plugin::<ContinuityResponse>("watchSystem", payload)));
    if !matches!(watched, Some(Ok(ContinuityResponse { ok: true, .. }))) {
        log::warn!("[notia:continuity] the system events are not watched");
    }
}

#[cfg(target_os = "android")]
fn system_event(app: &crate::host::AppHandle, message: &serde_json::Value) {
    match message.get("type").and_then(serde_json::Value::as_str) {
        Some("network") => {
            if message.get("available").and_then(serde_json::Value::as_bool).unwrap_or(false) {
                crate::app_lifecycle::network_available(app);
            } else {
                crate::app_lifecycle::network_lost(app);
            }
        }
        Some("foreground") => crate::app_lifecycle::came_to_front(app),
        Some("background") => crate::app_lifecycle::went_to_back(app),
        Some("trimMemory") => {
            let level = message.get("level").and_then(serde_json::Value::as_i64).unwrap_or_default();
            crate::app_lifecycle::trim_memory(app, level);
        }
        _ => {}
    }
}

/// Starts or stops the resident service («Mantener Notia activo en segundo
/// plano»): a foreground service that keeps the process, and with it the
/// databases, caches and sync, alive while the window is closed.
#[cfg(target_os = "android")]
pub fn set_resident(state: &ContinuityState, enabled: bool) -> bool {
    let Ok(guard) = state.handle.lock() else {
        return false;
    };
    let Some(handle) = guard.as_ref() else {
        return false;
    };
    match handle.run_mobile_plugin::<ContinuityResponse>("setResident", serde_json::json!({ "enabled": enabled })) {
        Ok(response) => {
            if !response.ok {
                log::warn!("[notia:continuity] the resident service refused: {}", response.error.unwrap_or_default());
            }
            response.ok
        }
        Err(_) => false,
    }
}

#[cfg(not(target_os = "android"))]
pub fn set_resident(_state: &ContinuityState, _enabled: bool) -> bool {
    false
}

#[cfg(not(target_os = "android"))]
pub fn begin_android_work(_state: &ContinuityState, _work_kind: Option<&str>) -> bool {
    true
}

#[cfg(not(target_os = "android"))]
pub fn end_android_work(_state: &ContinuityState) -> bool {
    true
}

pub fn init() -> TauriPlugin<Wry> {
    PluginBuilder::new("notia-continuity")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                match api.register_android_plugin("com.gabriel.notia", "ContinuityPlugin") {
                    Ok(handle) => {
                        app.manage(ContinuityState {
                            handle: Mutex::new(Some(handle)),
                        });
                        // After the setup: the plugin answers once Tauri runs.
                        let app = app.clone();
                        let _ = std::thread::Builder::new().name("notia-continuity-start".into()).spawn(move || {
                            watch_system(&app);
                            crate::app_lifecycle::apply_keep_running(&app);
                        });
                    }
                    Err(error) => {
                        log::error!("[notia:continuity] Android plugin unavailable: {error}");
                        app.manage(ContinuityState::unavailable());
                    }
                }
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = (app, api);
                app.manage(ContinuityState::empty());
            }
            Ok(())
        })
        .build()
}
