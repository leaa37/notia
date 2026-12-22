//! «Compartir la ubicación de este dispositivo»: an Android copy sends its
//! position to its host, and the host shows where each device was.
//!
//! - **Phone.** The person turns it on in Settings → General; Android asks
//!   for the location permission (and, for the app closed, «Permitir todo el
//!   tiempo»). While it is on, a fixed notification says so, also with the
//!   app closed. Every minute the phone reads one position
//!   (`LocationPlugin.kt`) and sends it with the Owner's session
//!   (`host_client::call_host`, command `device_location_report`). It runs
//!   while the backend lives: the window open, «Mantener Notia activo», or
//!   the periodic work of the backend's own process (`android_process`,
//!   every 15 minutes at most). When the host asks for a fix, the phone
//!   hears it on its long polling (`host_client::follow_host_changes`) and
//!   sends one at once ([`answer_request`]).
//! - **Host (Windows and Linux).** It keeps the last fixes (`MAX_FIXES`) of
//!   each device in `device-locations.json` in its app data, and the
//!   settings list them with a link to the map. The person can forget a
//!   device, or ask the phones for their location now
//!   ([`device_location_request`], and the assistant's
//!   `request_device_location`), which waits for their answer.
//!
//! Rules (what a fix is, when to send, what the settings say) live in
//! `backend_core::device_location`. No position goes to the log.

use std::path::PathBuf;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::backend::device_location::{
    awaited_devices, notice_text, report_due, request_message, request_outcome, request_tool_answer, sharing_view,
    DeviceLocationView, DeviceLocations, LocationReport, RequestOutcome, SharingInput, SharingView, REQUEST_TOOL,
    REQUEST_WAIT_MS,
};
use crate::backend::{BackendError, BackendErrorCode};
use crate::host::plugin::{Builder as PluginBuilder, TauriPlugin};
use crate::host::{AppHandle, Manager, Wry};

#[cfg(target_os = "android")]
use crate::host::plugin::PluginHandle;

const FILE: &str = "device-locations.json";
/// 16 devices with twelve hours of fixes each take about 1 MiB.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// How often the phone checks whether a fix is due: a fix is due every
/// minute, so a longer tick would send every two.
const TICK: Duration = Duration::from_secs(10);
/// The section of the device preferences.
const PREFERENCE: &str = "locationSharing";

/// What the phone remembers of its last reports, while it runs.
#[derive(Debug, Default)]
struct Progress {
    last_sent: Option<u64>,
    last_failed: Option<u64>,
    last_error: Option<String>,
}

#[derive(Default)]
pub(crate) struct DeviceLocationState {
    /// Host: one writer of the file at a time.
    store: Mutex<()>,
    /// Host: fixes received, to wake whoever waits for an answer.
    arrivals: Mutex<u64>,
    arrived: Condvar,
    progress: Mutex<Progress>,
    /// Phone: one report at a time.
    sending: tokio::sync::Mutex<()>,
    #[cfg(target_os = "android")]
    plugin: Mutex<Option<PluginHandle<Wry>>>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or_default()
}

fn storage() -> BackendError {
    BackendError::new(BackendErrorCode::Storage, "No se pudieron guardar las ubicaciones de los dispositivos.", true)
}

fn state(app: &AppHandle) -> crate::host::State<'_, DeviceLocationState> {
    app.state::<DeviceLocationState>()
}

// ---------- Host: the devices' fixes ----------

fn file(app: &AppHandle) -> Result<PathBuf, BackendError> {
    app.path().app_data_dir().map(|directory| directory.join(FILE)).map_err(|_| storage())
}

fn load(app: &AppHandle) -> DeviceLocations {
    let Ok(path) = file(app) else { return DeviceLocations::default() };
    let small = std::fs::metadata(&path).map(|metadata| metadata.len() <= MAX_BYTES).unwrap_or(false);
    if !small {
        return DeviceLocations::default();
    }
    std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn save(app: &AppHandle, locations: &DeviceLocations) -> Result<(), BackendError> {
    let path = file(app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| storage())?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_vec(locations).map_err(|_| storage())?).map_err(|_| storage())?;
    std::fs::rename(&temporary, &path).map_err(|_| storage())
}

fn change<T>(app: &AppHandle, edit: impl FnOnce(&mut DeviceLocations) -> Result<T, BackendError>) -> Result<T, BackendError> {
    let state = state(app);
    let _guard = state.store.lock().map_err(|_| storage())?;
    let mut locations = load(app);
    let result = edit(&mut locations)?;
    save(app, &locations)?;
    Ok(result)
}

/// A phone's fix reaches its host (remote command, Owner's session).
pub(crate) fn device_location_report(app: &AppHandle, report: LocationReport) -> Result<(), BackendError> {
    change(app, |locations| {
        locations
            .record(&report, now_ms())
            .map_err(|error| BackendError::new(BackendErrorCode::InvalidInput, error.message(), false))
    })?;
    let state = state(app);
    if let Ok(mut arrivals) = state.arrivals.lock() {
        *arrivals += 1;
    }
    state.arrived.notify_all();
    Ok(())
}

/// Asks the phones for a fix now and waits, up to [`REQUEST_WAIT_MS`],
/// until those it waits for (`awaited_devices`: the one `wanted` names, or
/// those that share lately) answer. Blocks: call it off the async threads.
fn request_and_wait(app: &AppHandle, wanted: &str) -> Result<(DeviceLocations, RequestOutcome), BackendError> {
    let asked = now_ms();
    let awaited = awaited_devices(&device_locations_store(app), wanted, asked)?;
    if awaited.is_empty() {
        return Ok((DeviceLocations::default(), RequestOutcome::default()));
    }
    crate::sync_signal::request_location();
    let deadline = Instant::now() + Duration::from_millis(REQUEST_WAIT_MS);
    let state = state(app);
    loop {
        let seen = state.arrivals.lock().map(|arrivals| *arrivals).unwrap_or_default();
        let locations = device_locations_store(app);
        let outcome = request_outcome(&locations, &awaited, asked);
        let now = Instant::now();
        if outcome.missing.is_empty() || now >= deadline {
            return Ok((locations, outcome));
        }
        let Ok(arrivals) = state.arrivals.lock() else { return Ok((locations, outcome)) };
        if *arrivals == seen {
            let _ = state.arrived.wait_timeout(arrivals, deadline - now);
        }
    }
}

/// What the computer shows after asking its phones for their location.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocationRequestView {
    pub(crate) devices: Vec<DeviceLocationView>,
    pub(crate) message: String,
}

/// «Pedir ubicación ahora» of the computer's settings: asks every phone
/// that shares lately and answers once they did, or after the wait.
pub(crate) async fn device_location_request(app: AppHandle) -> Result<LocationRequestView, BackendError> {
    let asking = app.clone();
    let (locations, outcome) = crate::host::async_runtime::spawn_blocking(move || request_and_wait(&asking, ""))
        .await
        .map_err(|_| BackendError::new(BackendErrorCode::Internal, "No se pudo pedir la ubicación.", true))??;
    let message = request_message(&locations, &outcome);
    Ok(LocationRequestView { devices: device_locations(&app), message })
}

/// The host asked for a fix: a phone that shares sends one now, if it was
/// not sending already.
pub(crate) fn answer_request(app: &AppHandle) {
    if !enabled(app) {
        return;
    }
    let app = app.clone();
    crate::host::async_runtime::spawn(async move {
        let _ = report(&app, true).await;
    });
}

/// The devices that shared their location with this computer.
pub(crate) fn device_locations(app: &AppHandle) -> Vec<DeviceLocationView> {
    device_locations_store(app).view()
}

/// A device-location tool of the assistant, over what this computer keeps;
/// the times are the computer's (the person's) local time.
/// `request_device_location` asks the phones and waits for them, so it
/// blocks up to [`REQUEST_WAIT_MS`]: the executor runs tools off the async
/// threads.
pub(crate) fn execute_tool(app: &AppHandle, tool: &str, arguments: &Value) -> Result<Value, BackendError> {
    let local_time = |at: u64| {
        chrono::DateTime::from_timestamp_millis(at as i64)
            .map(|time| time.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default()
    };
    if tool == REQUEST_TOOL {
        let wanted = arguments.get("device").and_then(Value::as_str).unwrap_or_default();
        let (locations, outcome) = request_and_wait(app, wanted)?;
        return Ok(request_tool_answer(&locations, &outcome, now_ms(), &local_time));
    }
    crate::backend::device_location::execute_tool(&device_locations_store(app), tool, arguments, now_ms(), &local_time)
}

fn device_locations_store(app: &AppHandle) -> DeviceLocations {
    let state = state(app);
    let _guard = state.store.lock();
    load(app)
}

/// Forgets a device and every fix of it.
pub(crate) fn device_location_forget(app: &AppHandle, device_id: &str) -> Result<Vec<DeviceLocationView>, BackendError> {
    change(app, |locations| {
        locations.forget(device_id);
        Ok(locations.view())
    })
}

// ---------- Phone: the sharing ----------

fn enabled(app: &AppHandle) -> bool {
    crate::device_preferences::section(app, PREFERENCE)["enabled"] == true
}

/// Whether Notia keeps running with the window closed, and whether it
/// wakes up by itself (the backend's own process).
fn background_modes(app: &AppHandle) -> (bool, bool) {
    let background = crate::device_preferences::section(app, "background");
    (background["keepRunning"] == true, background["separateProcess"] == true)
}

/// Whether Android allows the location (in use, always).
#[derive(Debug, Default, Clone, Copy, serde::Deserialize)]
struct Access {
    #[serde(default)]
    foreground: bool,
    #[serde(default)]
    background: bool,
}

fn current_view(app: &AppHandle, access: Access) -> SharingView {
    let progress = state(app).progress.lock().map(|progress| (progress.last_sent, progress.last_error.clone())).unwrap_or_default();
    let (keeps_running, separate_process) = background_modes(app);
    sharing_view(&SharingInput {
        android: cfg!(target_os = "android"),
        client: crate::connection::is_client(app),
        enabled: enabled(app),
        foreground: access.foreground,
        background: access.background,
        keeps_running,
        separate_process,
        last_sent: progress.0,
        last_error: progress.1,
    })
}

/// What Settings → General shows about the sharing of this device.
pub(crate) async fn location_sharing_status(app: AppHandle) -> SharingView {
    let access = native::access(&app).await;
    current_view(&app, access)
}

fn unavailable(view: &SharingView) -> BackendError {
    BackendError::new(BackendErrorCode::Unsupported, view.message.clone(), false)
}

/// Turns the sharing on (asking Android for the permission) or off.
pub(crate) async fn location_sharing_set(app: AppHandle, on: bool) -> Result<SharingView, BackendError> {
    if !on {
        crate::device_preferences::update_section(&app, PREFERENCE, |_| Ok(json!({ "enabled": false })))?;
        if let Ok(mut progress) = state(&app).progress.lock() {
            *progress = Progress::default();
        }
        native::clear_notice(&app).await;
        return Ok(location_sharing_status(app).await);
    }
    let before = location_sharing_status(app.clone()).await;
    if before.state == crate::backend::device_location::SharingState::Unavailable {
        return Err(unavailable(&before));
    }
    let mut access = native::access(&app).await;
    if !access.foreground {
        native::request(&app, "location").await;
        access = native::access(&app).await;
    }
    if !access.foreground {
        return Err(BackendError::new(
            BackendErrorCode::Forbidden,
            "Android no le dio la ubicación a Notia. Permitíla en Ajustes → Aplicaciones → Notia → Permisos → Ubicación.",
            false,
        ));
    }
    crate::device_preferences::update_section(&app, PREFERENCE, |_| Ok(json!({ "enabled": true })))?;
    native::show_notice(&app, &notice_text(None)).await;
    // The first fix goes now; the settings do not wait for it.
    let reporter = app.clone();
    crate::host::async_runtime::spawn(async move {
        let _ = report(&reporter, true).await;
    });
    Ok(current_view(&app, access))
}

/// Takes the person to «Permitir todo el tiempo».
pub(crate) async fn location_sharing_allow_always(app: AppHandle) -> SharingView {
    native::request(&app, "backgroundLocation").await;
    location_sharing_status(app).await
}

/// Sends a fix now, whatever the interval says.
pub(crate) async fn location_sharing_send_now(app: AppHandle) -> Result<SharingView, BackendError> {
    let view = location_sharing_status(app.clone()).await;
    if view.state == crate::backend::device_location::SharingState::Unavailable || !view.enabled {
        return Err(unavailable(&view));
    }
    report(&app, true).await?;
    Ok(location_sharing_status(app).await)
}

/// The message of a position Android did not give.
fn fix_error(code: &str) -> BackendError {
    let message = match code {
        "permission" => "Android no le da la ubicación a Notia.",
        "disabled" => "La ubicación de este dispositivo está apagada en Android.",
        _ => "Android no pudo ubicar este dispositivo ahora.",
    };
    BackendError::new(BackendErrorCode::ProviderUnavailable, message, true)
}

/// Reads a fix and sends it to the host, when it is due (or `force`).
async fn report(app: &AppHandle, force: bool) -> Result<(), BackendError> {
    let state = state(app);
    let _sending = state.sending.lock().await;
    let due = {
        let progress = state.progress.lock().map_err(|_| storage())?;
        report_due(enabled(app), progress.last_sent, progress.last_failed, now_ms())
    };
    if !crate::connection::is_client(app) || !enabled(app) || (!force && !due) {
        return Ok(());
    }
    // The next one is due a minute after this one started, not after it
    // ended: locating the phone takes seconds.
    let started = now_ms();
    let result = send(app).await;
    let now = now_ms();
    if let Ok(mut progress) = state.progress.lock() {
        match &result {
            Ok(()) => *progress = Progress { last_sent: Some(started), ..Progress::default() },
            Err(error) => {
                progress.last_failed = Some(now);
                progress.last_error = Some(error.message.clone());
            }
        }
    }
    if result.is_ok() {
        let time = chrono::Local::now().format("%H:%M").to_string();
        native::show_notice(app, &notice_text(Some(&time))).await;
    } else if let Err(error) = &result {
        log::info!("[notia:location] the fix was not sent: {:?}", error.code);
    }
    result
}

async fn send(app: &AppHandle) -> Result<(), BackendError> {
    let fix = native::current(app).await?;
    let device_id = crate::connection::settings(app).device_id;
    let payload = json!({
        "deviceId": device_id,
        "deviceName": fix.device,
        "latitude": fix.latitude,
        "longitude": fix.longitude,
        "accuracy": fix.accuracy,
        "at": fix.at,
    });
    crate::host_client::call_host::<Value>(app, "device_location_report", json!({ "payload": payload })).await.map(|_| ())
}

/// The periodic work of the backend's own process: sends a fix if due.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) async fn report_if_due(app: &AppHandle) {
    let _ = report(app, false).await;
}

/// Keeps the notification as the preference says and sends a fix whenever
/// one is due, while this backend runs.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn start(app: &AppHandle) {
    let app = app.clone();
    crate::host::async_runtime::spawn(async move {
        if enabled(&app) {
            native::show_notice(&app, &notice_text(None)).await;
        } else {
            native::clear_notice(&app).await;
        }
        loop {
            let _ = report(&app, false).await;
            tokio::time::sleep(TICK).await;
        }
    });
}

/// One position read on the phone.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
#[derive(Debug, serde::Deserialize)]
struct NativeFix {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    code: String,
    #[serde(default)]
    latitude: f64,
    #[serde(default)]
    longitude: f64,
    #[serde(default)]
    accuracy: Option<f64>,
    #[serde(default)]
    at: u64,
    #[serde(default)]
    device: String,
}

#[cfg(target_os = "android")]
mod native {
    use super::*;

    fn handle(app: &AppHandle) -> Option<PluginHandle<Wry>> {
        state(app).plugin.lock().ok().and_then(|plugin| plugin.clone())
    }

    /// Runs a plugin command off the async threads: some wait for a dialog
    /// or for a fix.
    async fn run(app: &AppHandle, command: &'static str, payload: Value) -> Option<Value> {
        let handle = handle(app)?;
        crate::host::async_runtime::spawn_blocking(move || handle.run_mobile_plugin::<Value>(command, payload).ok())
            .await
            .ok()
            .flatten()
    }

    pub(super) async fn access(app: &AppHandle) -> Access {
        run(app, "access", json!({})).await.and_then(|answer| serde_json::from_value(answer).ok()).unwrap_or_default()
    }

    pub(super) async fn request(app: &AppHandle, alias: &str) {
        let _ = run(app, "requestPermissions", json!({ "permissions": [alias] })).await;
    }

    pub(super) async fn current(app: &AppHandle) -> Result<NativeFix, BackendError> {
        let answer = run(app, "currentLocation", json!({})).await.ok_or_else(|| fix_error("unavailable"))?;
        let fix: NativeFix = serde_json::from_value(answer).map_err(|_| fix_error("unavailable"))?;
        if fix.ok { Ok(fix) } else { Err(fix_error(&fix.code)) }
    }

    pub(super) async fn show_notice(app: &AppHandle, text: &str) {
        let _ = run(app, "showNotice", json!({ "text": text })).await;
    }

    pub(super) async fn clear_notice(app: &AppHandle) {
        let _ = run(app, "clearNotice", json!({})).await;
    }
}

#[cfg(not(target_os = "android"))]
mod native {
    use super::*;

    pub(super) async fn access(_app: &AppHandle) -> Access {
        Access::default()
    }

    pub(super) async fn request(_app: &AppHandle, _alias: &str) {}

    pub(super) async fn current(_app: &AppHandle) -> Result<NativeFix, BackendError> {
        Err(fix_error("unavailable"))
    }

    pub(super) async fn show_notice(_app: &AppHandle, _text: &str) {}

    pub(super) async fn clear_notice(_app: &AppHandle) {}
}

pub fn init() -> TauriPlugin<Wry> {
    PluginBuilder::new("notia-location")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                match api.register_android_plugin("com.gabriel.notia", "LocationPlugin") {
                    Ok(handle) => {
                        if let Ok(mut plugin) = app.state::<DeviceLocationState>().plugin.lock() {
                            *plugin = Some(handle);
                        }
                        start(app);
                    }
                    Err(error) => log::error!("[notia:location] Android plugin unavailable: {error}"),
                }
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = (app, api);
            }
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(directory: &std::path::Path) -> AppHandle {
        let app = crate::host::AppContext::new(
            crate::host::AppPaths::new(Some(directory.to_path_buf()), None),
            crate::host::HostPorts::default(),
        );
        app.manage(DeviceLocationState::default());
        app.manage(crate::connection::ConnectionState::default());
        app.manage(crate::device_preferences::DevicePreferencesState::default());
        app
    }

    fn report(at: u64) -> LocationReport {
        serde_json::from_value(json!({
            "deviceId": "telefono-1",
            "deviceName": "Pixel 8",
            "latitude": -31.4201,
            "longitude": -64.1888,
            "accuracy": 20.0,
            "at": at,
        }))
        .expect("report")
    }

    #[test]
    fn a_host_keeps_what_its_phones_send_and_forgets_on_request() {
        let directory = std::env::temp_dir().join(format!("notia-locations-{}", uuid::Uuid::new_v4()));
        let host = app(&directory);
        let now = now_ms();
        device_location_report(&host, report(now - 60_000)).expect("first");
        device_location_report(&host, report(now)).expect("second");
        let refused = device_location_report(&host, LocationReport { latitude: 120.0, ..report(now) }).expect_err("refused");
        assert_eq!(refused.code, BackendErrorCode::InvalidInput);

        // Read again from the file, as after a restart.
        let again = app(&directory);
        let devices = device_locations(&again);
        assert_eq!(devices.len(), 1);
        assert_eq!((devices[0].name.as_str(), devices[0].last.at, devices[0].history.len()), ("Pixel 8", now, 1));
        // The assistant reads the same file, with the computer's local time.
        let answer = execute_tool(&again, "get_device_location", &json!({ "device": "pixel" })).expect("tool");
        assert_eq!((answer["name"].as_str(), answer["last"]["minutesAgo"].as_u64()), (Some("Pixel 8"), Some(0)));
        assert_eq!(answer["history"].as_array().map(Vec::len), Some(1));
        assert_eq!(answer["last"]["localTime"].as_str().map(str::len), Some(19), "YYYY-MM-DD HH:MM:SS");
        assert!(device_location_forget(&again, "telefono-1").expect("forget").is_empty());
        assert!(device_locations(&host).is_empty());
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn the_computer_asks_its_phones_and_waits_for_their_answer() {
        let directory = std::env::temp_dir().join(format!("notia-locations-{}", uuid::Uuid::new_v4()));
        let host = app(&directory);
        // Without devices nobody is asked and it answers at once.
        let started = Instant::now();
        let (_, nobody) = request_and_wait(&host, "").expect("nobody");
        assert_eq!(nobody, RequestOutcome::default());
        assert!(started.elapsed() < Duration::from_secs(1));

        device_location_report(&host, report(now_ms() - 120_000)).expect("earlier fix");
        let requests = crate::sync_signal::location_requests();
        let phone = host.clone();
        let answer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            device_location_report(&phone, report(now_ms())).expect("answer");
        });
        let (_, outcome) = request_and_wait(&host, "pixel").expect("request");
        answer.join().expect("phone");
        assert!(crate::sync_signal::location_requests() > requests, "the copies hear the request");
        assert_eq!(outcome.answered, vec!["telefono-1".to_string()]);
        assert!(started.elapsed() < Duration::from_secs(10), "it does not wait the whole time once answered");
        let tool = execute_tool(&host, REQUEST_TOOL, &json!({ "device": "nadie" })).expect_err("unknown device");
        assert_eq!(tool.code, BackendErrorCode::InvalidInput);
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_computer_cannot_share_its_location() {
        let directory = std::env::temp_dir().join(format!("notia-locations-{}", uuid::Uuid::new_v4()));
        let computer = app(&directory);
        let view = crate::host::async_runtime::block_on(location_sharing_status(computer.clone()));
        assert_eq!(view.state, crate::backend::device_location::SharingState::Unavailable);
        assert!(crate::host::async_runtime::block_on(location_sharing_set(computer, true)).is_err());
    }
}
