//! What the system tells the app about itself: the network came or went,
//! the window came to the front or left it, memory is short. On Android the
//! continuity plugin sends these (`mobile_continuity::watch_system`); the
//! decisions are taken here.
// Only Android reports these events today.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use crate::host::AppHandle;

/// Android's `onTrimMemory` levels used here.
const TRIM_RUNNING_CRITICAL: i64 = 15;
const TRIM_BACKGROUND: i64 = 40;
const TRIM_MODERATE: i64 = 60;

/// The network is back: the host is checked at once.
pub(crate) fn network_available(app: &AppHandle) {
    crate::host_client::wake(app);
}

/// The network is gone: the link is offline now.
pub(crate) fn network_lost(app: &AppHandle) {
    crate::host_client::network_lost(app);
}

/// The window came back: what changed on either side while it was away is
/// synced now.
pub(crate) fn came_to_front(app: &AppHandle) {
    crate::host_client::wake(app);
    crate::host_mirror::sync_in_background(app);
}

/// The window left: what this device changed is sent before the system
/// freezes the process, under a foreground service so it is allowed to
/// finish.
pub(crate) fn went_to_back(app: &AppHandle) {
    if !crate::connection::is_client(app) {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("notia-leave-sync".into()).spawn(move || {
        crate::host::threads::lower_priority();
        let continuity = crate::host::Manager::try_state::<crate::mobile_continuity::ContinuityState>(&app);
        let held = continuity.is_some_and(|state| crate::mobile_continuity::begin_android_work(&state, Some("dataSync")));
        if let Err(error) = crate::host::async_runtime::block_on(crate::host_mirror::sync(&app)) {
            log::info!("[notia:lifecycle] the sync on leaving did not finish: {}", error.message);
        }
        if held {
            if let Some(state) = crate::host::Manager::try_state::<crate::mobile_continuity::ContinuityState>(&app) {
                crate::mobile_continuity::end_android_work(&state);
            }
        }
    });
    if spawned.is_err() {
        log::warn!("[notia:lifecycle] the sync on leaving did not start");
    }
}

/// Memory is short (Android's `onTrimMemory`): what can be loaded again is
/// let go before the system kills the process.
pub(crate) fn trim_memory(app: &AppHandle, level: i64) {
    let mut released = Vec::new();
    if level >= TRIM_RUNNING_CRITICAL && crate::services::speech_service::release_idle_model(app) {
        released.push("speech-model");
    }
    if level >= TRIM_BACKGROUND || level == TRIM_RUNNING_CRITICAL {
        release_storage_caches(app);
        crate::database::release_all_connections();
        released.push("storage-caches");
    }
    if level >= TRIM_MODERATE {
        crate::library_graph::forget_all_sources();
        released.push("graph-sources");
    }
    if !released.is_empty() {
        log::info!("[notia:lifecycle] memory level {level}: released {}", released.join(", "));
    }
}

#[cfg(target_os = "android")]
fn release_storage_caches(app: &AppHandle) {
    use crate::host::Manager;
    if let Some(state) = app.try_state::<crate::mobile_directory_picker::AndroidDirectoryPickerState>() {
        crate::mobile_directory_picker::release_lookup_cache(&state);
    }
}

#[cfg(not(target_os = "android"))]
fn release_storage_caches(_app: &AppHandle) {}

/// Applies «Mantener Notia activo en segundo plano» as saved for this device.
pub(crate) fn apply_keep_running(app: &AppHandle) {
    let keep = crate::device_preferences::section(app, "background")["keepRunning"].as_bool().unwrap_or(false);
    if let Some(state) = crate::host::Manager::try_state::<crate::mobile_continuity::ContinuityState>(app) {
        crate::mobile_continuity::set_resident(&state, keep);
    }
}
