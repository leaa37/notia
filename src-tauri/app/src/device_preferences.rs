//! Preferences of this device (publication server, voice models, the
//! editor's page setup and the pen) stored by the backend in the app data
//! directory, so backend services read them without the WebView. The rules
//! live in `backend_core::device_preferences` and `backend_core::page_setup`.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;
use crate::host::{AppHandle, Manager};

use crate::backend::device_preferences::normalize_device_preferences;
use crate::backend::page_setup::{page_geometry as geometry_of, page_setup_view};
use crate::backend::{BackendError, BackendErrorCode, PageGeometry};

const FILE: &str = "device-preferences.json";
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Default)]
pub(crate) struct DevicePreferencesState {
    lock: Mutex<()>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DevicePreferences {
    /// `false` until the preferences were saved once; the client may then
    /// migrate the copy older versions kept in the WebView.
    initialized: bool,
    preferences: Value,
}

fn storage() -> BackendError {
    BackendError::new(BackendErrorCode::Storage, "No se pudieron guardar las preferencias del dispositivo.", true)
}

fn file(app: &AppHandle) -> Result<PathBuf, BackendError> {
    app.path().app_data_dir().map(|directory| directory.join(FILE)).map_err(|_| storage())
}

fn read(app: &AppHandle) -> Option<Value> {
    let path = file(app).ok()?;
    if std::fs::metadata(&path).ok()?.len() > MAX_BYTES {
        return None;
    }
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Normalized preferences of one section (`taskManagerPublication`,
/// `speechRecognition`, `qwen3Tts`, `editorPage`, `pen`, `audioDevices`,
/// `meetingAiContext`); defaults when nothing was saved.
pub(crate) fn section(app: &AppHandle, key: &str) -> Value {
    normalize_device_preferences(&read(app).unwrap_or(Value::Null))[key].clone()
}

/// Page size, margins and numbering of the PDF exports, from the page setup.
pub(crate) fn page_geometry(app: &AppHandle) -> PageGeometry {
    geometry_of(&section(app, "editorPage"))
}

/// What the client receives: the stored preferences plus the page setup the
/// editor draws (formats, margins and the resulting page), which is derived
/// and never stored.
fn with_page_setup(mut preferences: Value) -> Value {
    let view = page_setup_view(&preferences["editorPage"]);
    if let Some(object) = preferences.as_object_mut() {
        object.insert("editorPageSetup".to_string(), view);
    }
    preferences
}

/// The editor's sections (`editorPage`, `editorPageSetup`, `pen`) of
/// `preferences` as the backend normalizes them, without storing anything:
/// a published Task Manager starts from the host's and keeps its changes in
/// the page.
pub(crate) fn editor_preferences_view(preferences: &Value) -> Value {
    let view = with_page_setup(normalize_device_preferences(preferences));
    serde_json::json!({
        "editorPage": view["editorPage"],
        "editorPageSetup": view["editorPageSetup"],
        "pen": view["pen"],
    })
}

/// The host's editor preferences, for a published Task Manager.
pub(crate) fn host_editor_preferences(app: &AppHandle) -> Value {
    editor_preferences_view(&read(app).unwrap_or(Value::Null))
}

pub(crate) fn backend_device_preferences(app: AppHandle) -> DevicePreferences {
    let stored = read(&app);
    DevicePreferences {
        initialized: stored.is_some(),
        preferences: with_page_setup(normalize_device_preferences(&stored.unwrap_or(Value::Null))),
    }
}

pub(crate) fn backend_save_device_preferences(app: AppHandle, preferences: Value) -> Result<Value, BackendError> {
    // Sections not sent keep their stored value.
    let normalized = update(&app, |merged| {
        if let (Some(target), Some(source)) = (merged.as_object_mut(), preferences.as_object()) {
            for (key, value) in source {
                target.insert(key.clone(), value.clone());
            }
        }
        Ok(())
    })?;
    if preferences.get("background").is_some() {
        crate::app_lifecycle::apply_keep_running(&app);
    }
    Ok(with_page_setup(normalized))
}

/// Replaces the section `key` with what `change` makes of the stored one.
pub(crate) fn update_section(
    app: &AppHandle,
    key: &str,
    change: impl FnOnce(&Value) -> Result<Value, BackendError>,
) -> Result<(), BackendError> {
    update(app, |merged| {
        let next = change(&normalize_device_preferences(merged)[key])?;
        if let Some(target) = merged.as_object_mut() {
            target.insert(key.to_string(), next);
        }
        Ok(())
    })
    .map(|_| ())
}

/// Stores the preferences as `change` leaves them, normalized, under the lock.
fn update(app: &AppHandle, change: impl FnOnce(&mut Value) -> Result<(), BackendError>) -> Result<Value, BackendError> {
    let state = app.state::<DevicePreferencesState>();
    let _guard = state.lock.lock().map_err(|_| storage())?;
    let mut merged = read(app).filter(Value::is_object).unwrap_or_else(|| Value::Object(Default::default()));
    change(&mut merged)?;
    let normalized = normalize_device_preferences(&merged);
    let path = file(app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| storage())?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, serde_json::to_string_pretty(&normalized).map_err(|_| storage())?).map_err(|_| storage())?;
    std::fs::rename(&temporary, &path).map_err(|_| storage())?;
    Ok(normalized)
}
