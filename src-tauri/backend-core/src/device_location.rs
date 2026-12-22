//! The location an Android copy shares with its host («Compartir la
//! ubicación de este dispositivo»): the person turns it on in the phone,
//! Android asks for the permission, and the phone sends a fix to its host
//! through the Owner's session every [`REPORT_INTERVAL_MS`], also with the
//! window closed when Android allows it «todo el tiempo». The computer can
//! also ask for a fix now: the phones hear it on their long polling of the
//! host and answer within seconds ([`awaited_devices`], [`request_outcome`]).
//!
//! These rules decide what a fix is, what the host keeps of each device,
//! when the phone sends the next one, whom a request waits for and what the
//! settings and the assistant say about it. Nothing here reads a sensor or a
//! file.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// How often a phone that shares its location sends a fix.
pub const REPORT_INTERVAL_MS: u64 = 60 * 1000;
/// A failed attempt waits this long before the next one.
pub const RETRY_AFTER_MS: u64 = 60 * 1000;
/// Fixes kept per device: twelve hours at one a minute.
pub const MAX_FIXES: usize = 720;
/// Earlier fixes the settings show of each device: the last hour.
pub const SETTINGS_HISTORY: usize = 60;
/// How long the computer waits for the phones after asking for a fix: the
/// phone hears it in seconds and Android may take up to 30 s to locate it.
pub const REQUEST_WAIT_MS: u64 = 45 * 1000;
/// A request without a device waits for those heard from in this time.
const ACTIVE_WITHIN_MS: u64 = 30 * 60 * 1000;
/// Devices a host keeps; the one heard from longest ago leaves first.
pub const MAX_DEVICES: usize = 16;
const MAX_ID_CHARS: usize = 64;
const MAX_NAME_CHARS: usize = 80;
/// Accuracy beyond this (meters) is not a position.
const MAX_ACCURACY_M: f64 = 100_000.0;
/// A fix dated this far after the host's clock is refused.
const MAX_CLOCK_SKEW_MS: u64 = 10 * 60 * 1000;
const UNNAMED_DEVICE: &str = "Android";

/// One position of a device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fix {
    pub latitude: f64,
    pub longitude: f64,
    /// Radius in meters, when the phone knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accuracy: Option<f64>,
    /// When the phone took it (ms since the epoch).
    pub at: u64,
}

/// What a phone sends to its host.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocationReport {
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
    pub latitude: f64,
    pub longitude: f64,
    #[serde(default)]
    pub accuracy: Option<f64>,
    pub at: u64,
}

/// Why a report is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportError {
    Device,
    Position,
    Time,
}

impl ReportError {
    pub fn message(self) -> &'static str {
        match self {
            Self::Device => "El dispositivo no es válido.",
            Self::Position => "La ubicación no es válida.",
            Self::Time => "La hora de la ubicación no es válida.",
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_CHARS && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The device's name without control characters, cut to a short line.
fn clean_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = cleaned.chars().take(MAX_NAME_CHARS).collect();
    if short.is_empty() { UNNAMED_DEVICE.to_string() } else { short }
}

/// The fix of `report`, checked against the host's clock `now`.
pub fn validate(report: &LocationReport, now: u64) -> Result<Fix, ReportError> {
    if !valid_id(&report.device_id) {
        return Err(ReportError::Device);
    }
    let latitude_ok = report.latitude.is_finite() && (-90.0..=90.0).contains(&report.latitude);
    let longitude_ok = report.longitude.is_finite() && (-180.0..=180.0).contains(&report.longitude);
    if !latitude_ok || !longitude_ok {
        return Err(ReportError::Position);
    }
    if report.at == 0 || report.at > now.saturating_add(MAX_CLOCK_SKEW_MS) {
        return Err(ReportError::Time);
    }
    let accuracy = report.accuracy.filter(|meters| meters.is_finite() && *meters >= 0.0 && *meters <= MAX_ACCURACY_M);
    Ok(Fix { latitude: report.latitude, longitude: report.longitude, accuracy, at: report.at })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceTrail {
    pub name: String,
    /// When the host last heard from the device.
    pub received_at: u64,
    /// Oldest first.
    pub fixes: Vec<Fix>,
}

/// What a host keeps: the last fixes of each device that shares.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DeviceLocations {
    #[serde(default)]
    pub devices: BTreeMap<String, DeviceTrail>,
}

impl DeviceLocations {
    /// Keeps the fix of `report`, received at `now`.
    pub fn record(&mut self, report: &LocationReport, now: u64) -> Result<(), ReportError> {
        let fix = validate(report, now)?;
        if !self.devices.contains_key(&report.device_id) && self.devices.len() >= MAX_DEVICES {
            let oldest = self.devices.iter().min_by_key(|(_, trail)| trail.received_at).map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.devices.remove(&oldest);
            }
        }
        let trail = self.devices.entry(report.device_id.clone()).or_default();
        trail.name = clean_name(&report.device_name);
        trail.received_at = now;
        // A fix sent again (the answer was lost) is kept once, in order.
        if !trail.fixes.iter().any(|kept| kept.at == fix.at) {
            trail.fixes.push(fix);
            trail.fixes.sort_by_key(|kept| kept.at);
        }
        let extra = trail.fixes.len().saturating_sub(MAX_FIXES);
        trail.fixes.drain(..extra);
        Ok(())
    }

    /// Forgets a device and its fixes; whether it was there.
    pub fn forget(&mut self, device_id: &str) -> bool {
        self.devices.remove(device_id).is_some()
    }

    /// The devices, the one with the newest fix first, with the earlier
    /// fixes the settings show.
    pub fn view(&self) -> Vec<DeviceLocationView> {
        self.view_with(SETTINGS_HISTORY)
    }

    /// The devices with up to `history` earlier fixes each.
    pub fn view_with(&self, history: usize) -> Vec<DeviceLocationView> {
        let mut devices: Vec<DeviceLocationView> = self
            .devices
            .iter()
            .filter_map(|(id, trail)| {
                let last = trail.fixes.last()?;
                Some(DeviceLocationView {
                    device_id: id.clone(),
                    name: trail.name.clone(),
                    received_at: trail.received_at,
                    last: FixView::of(last),
                    history: trail.fixes.iter().rev().skip(1).take(history).map(FixView::of).collect(),
                })
            })
            .collect();
        devices.sort_by(|a, b| b.last.at.cmp(&a.last.at).then_with(|| a.name.cmp(&b.name)));
        devices
    }
}

/// A fix as the settings show it, with the map that opens it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FixView {
    pub latitude: f64,
    pub longitude: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accuracy: Option<f64>,
    pub at: u64,
    pub map_url: String,
}

impl FixView {
    fn of(fix: &Fix) -> Self {
        Self { latitude: fix.latitude, longitude: fix.longitude, accuracy: fix.accuracy, at: fix.at, map_url: map_url(fix.latitude, fix.longitude) }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceLocationView {
    pub device_id: String,
    pub name: String,
    pub received_at: u64,
    pub last: FixView,
    /// The earlier fixes, newest first.
    pub history: Vec<FixView>,
}

/// OpenStreetMap with a marker on the position. The map opens only when the
/// person follows the link.
pub fn map_url(latitude: f64, longitude: f64) -> String {
    format!("https://www.openstreetmap.org/?mlat={latitude:.6}&mlon={longitude:.6}#map=17/{latitude:.6}/{longitude:.6}")
}

/// Whether the phone sends a fix now: never while sharing is off; after a
/// sent fix, once [`REPORT_INTERVAL_MS`] passed; after a failure, once
/// [`RETRY_AFTER_MS`] passed.
pub fn report_due(enabled: bool, last_sent: Option<u64>, last_failed: Option<u64>, now: u64) -> bool {
    if !enabled {
        return false;
    }
    let sent_long_ago = last_sent.is_none_or(|at| now.saturating_sub(at) >= REPORT_INTERVAL_MS);
    let failed_long_ago = last_failed.is_none_or(|at| now.saturating_sub(at) >= RETRY_AFTER_MS);
    sent_long_ago && failed_long_ago
}

/// What the phone knows about its sharing.
#[derive(Debug, Clone, Default)]
pub struct SharingInput {
    /// This device can share (Android).
    pub android: bool,
    /// This device is a copy of a host.
    pub client: bool,
    pub enabled: bool,
    /// Location allowed while Notia is in use.
    pub foreground: bool,
    /// Location allowed «todo el tiempo».
    pub background: bool,
    /// «Mantener Notia activo»: Notia keeps running with the window closed.
    pub keeps_running: bool,
    /// «Backend en un proceso aparte»: Notia wakes up now and then (every
    /// 15 minutes at most) with the window closed.
    pub separate_process: bool,
    pub last_sent: Option<u64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SharingState {
    /// Not an Android copy: nothing to share.
    Unavailable,
    Off,
    /// On, without the location permission.
    NeedsPermission,
    /// Shares while Notia is open; Android does not allow it «todo el tiempo».
    NeedsAllTheTime,
    /// Allowed always, but Notia stops when the window closes.
    NeedsKeepRunning,
    Sharing,
}

/// The settings' view of the sharing: Rust decides what they say.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharingView {
    pub state: SharingState,
    pub enabled: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_sent: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// The button that asks Android for «Permitir todo el tiempo».
    pub can_allow_always: bool,
}

pub fn sharing_view(input: &SharingInput) -> SharingView {
    let (state, message) = if !input.android {
        (SharingState::Unavailable, "Solo un teléfono o una tableta Android comparte su ubicación.".to_string())
    } else if !input.client {
        (SharingState::Unavailable, "Conectá este dispositivo a tu computadora en modo Cliente para compartir su ubicación con ella.".to_string())
    } else if !input.enabled {
        (SharingState::Off, "Tu computadora no recibe la ubicación de este dispositivo.".to_string())
    } else if !input.foreground {
        (SharingState::NeedsPermission, "Android no le da la ubicación a Notia. Permitíla en los ajustes del sistema.".to_string())
    } else if !input.background {
        (SharingState::NeedsAllTheTime, "Se comparte solo con Notia abierto. Para que siga con la app cerrada, elegí «Permitir todo el tiempo».".to_string())
    } else if input.keeps_running {
        (SharingState::Sharing, "Se comparte cada minuto, también con Notia cerrado, y tu computadora puede pedirla en cualquier momento.".to_string())
    } else if input.separate_process {
        (SharingState::NeedsKeepRunning, "Se comparte cada minuto con Notia abierto y cada 15 minutos con la app cerrada. Para que siga cada minuto, encendé «Mantener Notia activo en segundo plano».".to_string())
    } else {
        (SharingState::NeedsKeepRunning, "Se comparte cada minuto con Notia abierto. Para que siga con la app cerrada, encendé «Mantener Notia activo en segundo plano».".to_string())
    };
    let sharing = input.android && input.client && input.enabled;
    SharingView {
        state,
        enabled: input.enabled,
        message,
        last_sent: input.last_sent.filter(|_| sharing),
        last_error: input.last_error.clone().filter(|_| sharing),
        can_allow_always: sharing && input.foreground && !input.background,
    }
}

/// The fixed notification while the phone shares: Android shows it with the
/// app closed too, so the sharing is never hidden.
pub fn notice_text(last_sent: Option<&str>) -> String {
    match last_sent {
        Some(time) => format!("Tu computadora recibe la ubicación de este dispositivo. Última: {time}."),
        None => "Tu computadora recibe la ubicación de este dispositivo.".to_string(),
    }
}

// ---------- The agent's tools ----------

/// The tools of the assistant over the devices that share their location
/// with this computer: the Owner's only (`catalog::ToolPolicy::DeviceLocation`).
pub const DEVICE_LOCATION_TOOLS: [&str; 3] = ["list_device_locations", "get_device_location", REQUEST_TOOL];
/// The tool that asks the phones for a fix now and waits for it.
pub const REQUEST_TOOL: &str = "request_device_location";
/// Earlier fixes `get_device_location` returns when it is not told how many.
const DEFAULT_TOOL_HISTORY: usize = 10;
/// Earlier fixes it returns at most: two hours at one a minute.
const MAX_TOOL_HISTORY: u64 = 120;
/// A last fix older than this is not «where the device is now»: the phone
/// sends one every minute while it shares.
pub const STALE_AFTER_MS: u64 = 5 * 60 * 1000;
const NO_DEVICES: &str = "Ningún Android compartió su ubicación con esta computadora. Se enciende en cada teléfono o tableta conectado en modo Cliente: Configuración → General → «Ubicación de este dispositivo».";

pub fn is_device_location_tool(name: &str) -> bool {
    DEVICE_LOCATION_TOOLS.contains(&name)
}

/// Meters between two positions (haversine, mean Earth radius).
pub fn distance_meters(from: (f64, f64), to: (f64, f64)) -> f64 {
    const EARTH_RADIUS_M: f64 = 6_371_000.0;
    let (lat1, lat2) = (from.0.to_radians(), to.0.to_radians());
    let half_lat = (to.0 - from.0).to_radians() / 2.0;
    let half_lon = (to.1 - from.1).to_radians() / 2.0;
    let a = half_lat.sin().powi(2) + lat1.cos() * lat2.cos() * half_lon.sin().powi(2);
    2.0 * EARTH_RADIUS_M * a.sqrt().min(1.0).asin()
}

/// A fix as the agent reads it: the local time and how long ago, the
/// accuracy and the map; `from` adds how far it is from that position.
fn tool_fix(fix: &FixView, now: u64, local_time: &dyn Fn(u64) -> String, from: Option<&FixView>) -> serde_json::Value {
    let mut value = serde_json::json!({
        "latitude": fix.latitude,
        "longitude": fix.longitude,
        "localTime": local_time(fix.at),
        "minutesAgo": now.saturating_sub(fix.at) / 60_000,
        "mapUrl": fix.map_url,
    });
    if let Some(accuracy) = fix.accuracy {
        value["accuracyMeters"] = serde_json::json!(accuracy.round());
    }
    if let Some(from) = from {
        let meters = distance_meters((fix.latitude, fix.longitude), (from.latitude, from.longitude));
        value["metersFromLast"] = serde_json::json!(meters.round());
    }
    value
}

fn tool_device(device: &DeviceLocationView, now: u64, local_time: &dyn Fn(u64) -> String) -> serde_json::Value {
    serde_json::json!({
        "deviceId": device.device_id,
        "name": device.name,
        "last": tool_fix(&device.last, now, local_time, None),
        "stale": now.saturating_sub(device.last.at) > STALE_AFTER_MS,
        "earlierFixes": device.history.len(),
    })
}

/// The device `wanted` names: its id, its whole name or a part of it,
/// without case. Without `wanted`, the only device there is.
pub fn find_device<'a>(devices: &'a [DeviceLocationView], wanted: &str) -> Result<&'a DeviceLocationView, crate::error::BackendError> {
    let names = || devices.iter().map(|device| device.name.as_str()).collect::<Vec<_>>().join(", ");
    let wanted = wanted.trim().to_lowercase();
    if wanted.is_empty() {
        return match devices {
            [only] => Ok(only),
            _ => Err(crate::error::BackendError::invalid_input(format!("Hay varios dispositivos: decí cuál en device ({}).", names()))),
        };
    }
    if let Some(device) = devices.iter().find(|device| device.device_id.to_lowercase() == wanted || device.name.to_lowercase() == wanted) {
        return Ok(device);
    }
    let matches: Vec<_> = devices.iter().filter(|device| device.name.to_lowercase().contains(&wanted)).collect();
    match matches.as_slice() {
        [only] => Ok(only),
        [] => Err(crate::error::BackendError::invalid_input(format!("Ningún dispositivo se llama así. Los que comparten su ubicación: {}.", names()))),
        _ => Err(crate::error::BackendError::invalid_input(format!(
            "Varios dispositivos coinciden: {}. Usá su deviceId.",
            matches.iter().map(|device| format!("{} ({})", device.name, device.device_id)).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// Runs a device-location tool over what the host keeps. `local_time`
/// writes a time of the host's clock (the person's).
pub fn execute_tool(
    locations: &DeviceLocations,
    tool: &str,
    arguments: &serde_json::Value,
    now: u64,
    local_time: &dyn Fn(u64) -> String,
) -> Result<serde_json::Value, crate::error::BackendError> {
    let devices = locations.view_with(MAX_FIXES);
    if devices.is_empty() {
        return Ok(serde_json::json!({ "devices": [], "note": NO_DEVICES }));
    }
    match tool {
        "list_device_locations" => Ok(serde_json::json!({
            "now": local_time(now),
            "devices": devices.iter().map(|device| tool_device(device, now, local_time)).collect::<Vec<_>>(),
        })),
        "get_device_location" => {
            let wanted = arguments.get("device").and_then(serde_json::Value::as_str).unwrap_or_default();
            let device = find_device(&devices, wanted)?;
            let count = arguments
                .get("history")
                .and_then(serde_json::Value::as_u64)
                .map_or(DEFAULT_TOOL_HISTORY, |count| count.min(MAX_TOOL_HISTORY) as usize);
            let mut answer = tool_device(device, now, local_time);
            answer["now"] = serde_json::json!(local_time(now));
            answer["history"] = device.history.iter().take(count).map(|fix| tool_fix(fix, now, local_time, Some(&device.last))).collect();
            Ok(answer)
        }
        _ => Err(crate::error::BackendError::invalid_input("La herramienta de ubicación no existe.")),
    }
}

// ---------- A fix asked for now ----------

/// The devices a request for a fix waits for: the one `wanted` names, or
/// else those heard from in the last half hour (all, if none was).
pub fn awaited_devices(locations: &DeviceLocations, wanted: &str, now: u64) -> Result<Vec<String>, crate::error::BackendError> {
    let devices = locations.view_with(0);
    if devices.is_empty() {
        return Ok(Vec::new());
    }
    if !wanted.trim().is_empty() {
        return find_device(&devices, wanted).map(|device| vec![device.device_id.clone()]);
    }
    let active: Vec<String> = devices
        .iter()
        .filter(|device| now.saturating_sub(device.received_at) <= ACTIVE_WITHIN_MS)
        .map(|device| device.device_id.clone())
        .collect();
    Ok(if active.is_empty() { devices.into_iter().map(|device| device.device_id).collect() } else { active })
}

/// Which of the awaited devices sent a fix since the request (`since`, the
/// host's clock) and which did not yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestOutcome {
    pub answered: Vec<String>,
    pub missing: Vec<String>,
}

pub fn request_outcome(locations: &DeviceLocations, awaited: &[String], since: u64) -> RequestOutcome {
    let mut outcome = RequestOutcome::default();
    for id in awaited {
        let answered = locations.devices.get(id).is_some_and(|trail| trail.received_at >= since);
        if answered { outcome.answered.push(id.clone()) } else { outcome.missing.push(id.clone()) }
    }
    outcome
}

fn names(locations: &DeviceLocations, ids: &[String]) -> String {
    ids.iter().map(|id| locations.devices.get(id).map_or(id.as_str(), |trail| trail.name.as_str())).collect::<Vec<_>>().join(", ")
}

/// What the settings say after a request.
pub fn request_message(locations: &DeviceLocations, outcome: &RequestOutcome) -> String {
    if outcome.answered.is_empty() && outcome.missing.is_empty() {
        return NO_DEVICES.to_string();
    }
    let mut message = String::new();
    if !outcome.answered.is_empty() {
        message.push_str(&format!("Llegó la ubicación actualizada de {}.", names(locations, &outcome.answered)));
    }
    if !outcome.missing.is_empty() {
        if !message.is_empty() {
            message.push(' ');
        }
        message.push_str(&format!(
            "{} no respondió en {} segundos: puede estar sin conexión, apagado o con Notia cerrado sin «Mantener Notia activo».",
            names(locations, &outcome.missing),
            REQUEST_WAIT_MS / 1000
        ));
    }
    message
}

/// What `request_device_location` answers: the devices that sent a fresh
/// fix, with it, and the names of those that did not.
pub fn request_tool_answer(
    locations: &DeviceLocations,
    outcome: &RequestOutcome,
    now: u64,
    local_time: &dyn Fn(u64) -> String,
) -> serde_json::Value {
    if outcome.answered.is_empty() && outcome.missing.is_empty() {
        return serde_json::json!({ "devices": [], "note": NO_DEVICES });
    }
    let devices = locations.view_with(0);
    let pick = |ids: &[String]| devices.iter().filter(|device| ids.contains(&device.device_id)).collect::<Vec<_>>();
    serde_json::json!({
        "now": local_time(now),
        "answered": pick(&outcome.answered).into_iter().map(|device| tool_device(device, now, local_time)).collect::<Vec<_>>(),
        "noAnswer": pick(&outcome.missing).into_iter().map(|device| tool_device(device, now, local_time)).collect::<Vec<_>>(),
        "message": request_message(locations, outcome),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    fn report(id: &str, at: u64) -> LocationReport {
        LocationReport { device_id: id.into(), device_name: "Samsung SM-A546E".into(), latitude: -34.6037, longitude: -58.3816, accuracy: Some(12.5), at }
    }

    #[test]
    fn a_fix_must_be_a_place_on_earth_at_a_sane_time() {
        assert!(validate(&report("tel-1", NOW), NOW).is_ok());
        assert_eq!(validate(&LocationReport { latitude: 91.0, ..report("tel-1", NOW) }, NOW), Err(ReportError::Position));
        assert_eq!(validate(&LocationReport { longitude: f64::NAN, ..report("tel-1", NOW) }, NOW), Err(ReportError::Position));
        assert_eq!(validate(&report("../x", NOW), NOW), Err(ReportError::Device));
        assert_eq!(validate(&report("tel-1", NOW + 3_600_000), NOW), Err(ReportError::Time));
        let vague = validate(&LocationReport { accuracy: Some(-1.0), ..report("tel-1", NOW) }, NOW).expect("fix");
        assert_eq!(vague.accuracy, None);
    }

    #[test]
    fn a_host_keeps_the_last_fixes_of_each_device_once() {
        let mut locations = DeviceLocations::default();
        for minute in 0..(MAX_FIXES as u64 + 5) {
            locations.record(&report("tel-1", NOW + minute * 60_000), NOW + minute * 60_000).expect("record");
        }
        let last = NOW + 60_000 * (MAX_FIXES as u64 + 4);
        locations.record(&report("tel-1", last), last).expect("again");
        let trail = &locations.devices["tel-1"];
        assert_eq!(trail.fixes.len(), MAX_FIXES);
        assert_eq!(trail.fixes.last().map(|fix| fix.at), Some(last));
        let view = locations.view_with(MAX_FIXES);
        assert_eq!(view[0].history.len(), MAX_FIXES - 1);
        assert_eq!(locations.view()[0].history.len(), SETTINGS_HISTORY, "the settings show the last hour");
        assert!(view[0].history[0].at > view[0].history[1].at, "newest first");
        assert!(view[0].last.map_url.starts_with("https://www.openstreetmap.org/?mlat=-34.603700&mlon=-58.381600"));
        assert!(locations.forget("tel-1"));
        assert!(locations.view().is_empty());
    }

    #[test]
    fn the_device_heard_from_longest_ago_leaves_first() {
        let mut locations = DeviceLocations::default();
        for index in 0..MAX_DEVICES as u64 {
            locations.record(&report(&format!("tel-{index}"), NOW), NOW + index).expect("record");
        }
        locations.record(&LocationReport { device_name: "  Nuevo\u{7}  teléfono ".into(), ..report("nuevo", NOW) }, NOW + 100).expect("record");
        assert_eq!(locations.devices.len(), MAX_DEVICES);
        assert!(!locations.devices.contains_key("tel-0"));
        assert_eq!(locations.devices["nuevo"].name, "Nuevo teléfono");
    }

    #[test]
    fn the_phone_sends_every_minute() {
        assert!(!report_due(false, None, None, NOW));
        assert!(report_due(true, None, None, NOW));
        assert!(!report_due(true, Some(NOW - 30_000), None, NOW));
        assert!(report_due(true, Some(NOW - 60_000), None, NOW));
        assert!(!report_due(true, None, Some(NOW - 30_000), NOW));
        assert!(report_due(true, None, Some(NOW - RETRY_AFTER_MS), NOW));
    }

    #[test]
    fn the_settings_say_what_is_missing() {
        let phone = SharingInput { android: true, client: true, enabled: true, foreground: true, background: true, keeps_running: true, last_sent: Some(NOW), ..SharingInput::default() };
        let state = |input: SharingInput| sharing_view(&input).state;
        assert_eq!(state(SharingInput { android: false, ..phone.clone() }), SharingState::Unavailable);
        assert_eq!(state(SharingInput { client: false, ..phone.clone() }), SharingState::Unavailable);
        assert_eq!(state(SharingInput { enabled: false, ..phone.clone() }), SharingState::Off);
        assert_eq!(state(SharingInput { foreground: false, background: false, ..phone.clone() }), SharingState::NeedsPermission);
        let while_open = sharing_view(&SharingInput { background: false, ..phone.clone() });
        assert_eq!((while_open.state, while_open.can_allow_always), (SharingState::NeedsAllTheTime, true));
        assert_eq!(state(SharingInput { keeps_running: false, ..phone.clone() }), SharingState::NeedsKeepRunning);
        let woken = sharing_view(&SharingInput { keeps_running: false, separate_process: true, ..phone.clone() });
        assert!(woken.message.contains("cada 15 minutos"));
        let sharing = sharing_view(&phone);
        assert_eq!((sharing.state, sharing.last_sent, sharing.can_allow_always), (SharingState::Sharing, Some(NOW), false));
        assert_eq!(sharing_view(&SharingInput { enabled: false, ..phone }).last_sent, None);
    }

    #[test]
    fn the_agent_reads_where_each_device_is_and_was() {
        let time = |at: u64| format!("t{}", (at - NOW) / 60_000);
        let none = execute_tool(&DeviceLocations::default(), "list_device_locations", &serde_json::json!({}), NOW, &time).expect("empty");
        assert!(none["note"].as_str().is_some_and(|note| note.contains("Ubicación de este dispositivo")));
        let mut locations = DeviceLocations::default();
        locations.record(&LocationReport { device_name: "Lenovo TB520FU".into(), ..report("tab", NOW) }, NOW).expect("tablet");
        locations.record(&LocationReport { latitude: -34.6047, ..report("tel", NOW) }, NOW).expect("phone");
        locations.record(&report("tel", NOW + 600_000), NOW + 600_000).expect("phone again");
        let now = NOW + 60 * 60_000;
        assert_eq!(STALE_AFTER_MS, 5 * 60_000);
        let list = execute_tool(&locations, "list_device_locations", &serde_json::json!({}), now, &time).expect("list");
        assert_eq!(list["devices"][0]["name"], "Samsung SM-A546E");
        assert_eq!(list["devices"][0]["last"]["localTime"], "t10");
        assert_eq!(list["devices"][0]["last"]["minutesAgo"], 50);
        assert_eq!(list["devices"][0]["stale"], true);
        let phone = execute_tool(&locations, "get_device_location", &serde_json::json!({"device": "samsung"}), NOW + 600_000, &time).expect("phone");
        assert_eq!(phone["stale"], false);
        assert_eq!(phone["history"][0]["metersFromLast"], 111.0);
        assert_eq!(phone["last"]["accuracyMeters"], 13.0);
        let none_back = execute_tool(&locations, "get_device_location", &serde_json::json!({"device": "tab", "history": 0}), now, &time).expect("by id");
        assert_eq!(none_back["name"], "Lenovo TB520FU");
        assert!(none_back["history"].as_array().is_some_and(Vec::is_empty));
        assert!(execute_tool(&locations, "get_device_location", &serde_json::json!({}), now, &time).is_err(), "two devices: which one");
        assert!(execute_tool(&locations, "get_device_location", &serde_json::json!({"device": "iphone"}), now, &time).is_err());
    }

    #[test]
    fn a_request_waits_for_the_devices_that_share_and_says_who_answered() {
        let time = |at: u64| format!("t{}", at.saturating_sub(NOW) / 60_000);
        assert!(awaited_devices(&DeviceLocations::default(), "", NOW).expect("none").is_empty());
        let empty = request_tool_answer(&DeviceLocations::default(), &RequestOutcome::default(), NOW, &time);
        assert!(empty["note"].is_string());
        let mut locations = DeviceLocations::default();
        locations.record(&LocationReport { device_name: "Lenovo TB520FU".into(), ..report("tab", NOW) }, NOW).expect("tablet");
        let later = NOW + 2 * ACTIVE_WITHIN_MS;
        locations.record(&report("tel", later), later).expect("phone");
        // Without a device: those heard from lately; named: that one.
        assert_eq!(awaited_devices(&locations, "", later).expect("active"), vec!["tel".to_string()]);
        assert_eq!(awaited_devices(&locations, "lenovo", later).expect("named"), vec!["tab".to_string()]);
        assert!(awaited_devices(&locations, "iphone", later).is_err());
        let quiet = later + 3 * ACTIVE_WITHIN_MS;
        assert_eq!(awaited_devices(&locations, "", quiet).expect("all").len(), 2, "none lately: all of them");

        let asked = later + 1_000;
        let awaited = vec!["tel".to_string(), "tab".to_string()];
        let before = request_outcome(&locations, &awaited, asked);
        assert_eq!(before.missing.len(), 2);
        locations.record(&report("tel", asked + 5_000), asked + 5_000).expect("answer");
        let outcome = request_outcome(&locations, &awaited, asked);
        assert_eq!((outcome.answered.clone(), outcome.missing.clone()), (vec!["tel".to_string()], vec!["tab".to_string()]));
        let message = request_message(&locations, &outcome);
        assert!(message.starts_with("Llegó la ubicación actualizada de Samsung SM-A546E."), "{message}");
        assert!(message.contains("Lenovo TB520FU no respondió en 45 segundos"), "{message}");
        let answer = request_tool_answer(&locations, &outcome, asked + 6_000, &time);
        assert_eq!(answer["answered"][0]["deviceId"], "tel");
        assert_eq!(answer["noAnswer"][0]["name"], "Lenovo TB520FU");
    }
}
