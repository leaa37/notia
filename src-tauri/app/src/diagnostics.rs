//! Diagnostics a person can export without a cable or developer tools.
//!
//! - **Log.** [`init_logging`] installs the platform logger (logcat on
//!   Android, the console elsewhere) behind one that also keeps the last
//!   lines in memory. Android never calls `main`: the mobile entry point
//!   calls it too, or the phone would log nothing.
//! - **Panics.** The panic hook writes the message and place of a panic in
//!   the log and in `diagnostics/last-panic.txt` of the app data, which
//!   survives the app closing.
//! - **Export.** `diagnostics_report` gives the text; `diagnostics_save`
//!   writes it as a file of the library (`Diagnóstico/…`), which syncs to
//!   the host like any other file.
//!
//! Lines never keep `content://` or `file://` addresses (only their kind),
//! and the log is meant for names of operations and errors, never content.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Mutex, Once, OnceLock};

use serde::{Deserialize, Serialize};

use crate::backend::{BackendError, BackendErrorCode, DocumentLocatorDto};
use crate::host::{AppHandle, Manager};

/// Lines kept in memory.
const KEPT_LINES: usize = 1500;
/// Longest line kept.
const MAX_LINE: usize = 600;
const PANIC_FILE: &str = "last-panic.txt";
const FOLDER: &str = "diagnostics";
/// Folder of the library where `diagnostics_save` writes.
const LIBRARY_FOLDER: &str = "Diagnóstico";

fn lines() -> &'static Mutex<VecDeque<String>> {
    static LINES: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    LINES.get_or_init(|| Mutex::new(VecDeque::with_capacity(KEPT_LINES)))
}

/// Where the panic of a previous run is kept, once the app knows its data
/// folder (`remember_data_dir`).
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

fn keep(line: String) {
    let mut kept = lines().lock().unwrap_or_else(|error| error.into_inner());
    if kept.len() >= KEPT_LINES {
        kept.pop_front();
    }
    kept.push_back(line);
}

/// A line without private addresses, cut to [`MAX_LINE`].
fn scrub(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_LINE));
    let mut rest = text;
    while let Some(start) = ["content://", "file://"].iter().filter_map(|scheme| rest.find(scheme).map(|at| (at, *scheme))).min() {
        let (at, scheme) = start;
        out.push_str(&rest[..at]);
        out.push_str(scheme);
        out.push('…');
        let after = &rest[at + scheme.len()..];
        let end = after.find(|character: char| character.is_whitespace() || character == '"' || character == '\'').unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    if out.len() > MAX_LINE {
        let mut cut = MAX_LINE;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        out.push('…');
    }
    out
}

fn now_text() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let seconds = (ms / 1000) % 86_400;
    format!("{:02}:{:02}:{:02}.{:03}Z", seconds / 3600, (seconds / 60) % 60, seconds % 60, ms % 1000)
}

struct Recorder {
    inner: Box<dyn log::Log>,
}

impl Recorder {
    /// Warnings and errors of everything; information only of Notia.
    fn records(metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
            || (metadata.level() <= log::Level::Info && metadata.target().starts_with("notia"))
    }
}

impl log::Log for Recorder {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        Self::records(metadata) || self.inner.enabled(metadata)
    }

    fn log(&self, record: &log::Record<'_>) {
        if Self::records(record.metadata()) {
            keep(scrub(&format!("{} {:<5} {}", now_text(), record.level(), record.args())));
        }
        if self.inner.enabled(record.metadata()) {
            self.inner.log(record);
        }
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

/// Installs the logger of the process once, and the panic hook.
pub fn init_logging() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let recorder = Recorder { inner: platform_logger() };
        if log::set_boxed_logger(Box::new(recorder)).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
        install_panic_hook();
    });
}

#[cfg(target_os = "android")]
fn platform_logger() -> Box<dyn log::Log> {
    let filter = android_logger::FilterBuilder::new()
        .filter_level(log::LevelFilter::Warn)
        .filter_module("notia_telegram_ai", log::LevelFilter::Info)
        .filter_module("notia_telegram", log::LevelFilter::Info)
        .filter_module("notia_turn", log::LevelFilter::Info)
        .filter_module("notia_app", log::LevelFilter::Info)
        .build();
    Box::new(android_logger::AndroidLogger::new(
        android_logger::Config::default().with_tag("notia").with_max_level(log::LevelFilter::Info).with_filter(filter),
    ))
}

#[cfg(not(target_os = "android"))]
fn platform_logger() -> Box<dyn log::Log> {
    Box::new(
        env_logger::Builder::new()
            .filter_level(log::LevelFilter::Error)
            .filter_module("notia_telegram_ai", log::LevelFilter::Info)
            .filter_module("notia_telegram", log::LevelFilter::Info)
            .filter_module("notia_turn", log::LevelFilter::Info)
            .parse_default_env()
            .build(),
    )
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|location| format!("{}:{}", location.file(), location.line())).unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "panic".to_string());
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let line = scrub(&format!("{} PANIC [{thread}] {message} at {place}", now_text()));
        keep(line.clone());
        if let Some(folder) = DATA_DIR.get() {
            let _ = std::fs::create_dir_all(folder);
            let _ = std::fs::write(folder.join(PANIC_FILE), format!("{line}\n"));
        }
        previous(info);
    }));
}

/// Tells the diagnostics where the app keeps its data, for the panic file.
pub(crate) fn remember_data_dir(app: &AppHandle) {
    if let Ok(folder) = app.path().app_data_dir() {
        let _ = DATA_DIR.set(folder.join(FOLDER));
    }
}

/// The lines this process keeps. A window whose backend runs in another
/// process (the daemon, Android's backend process) hands its own lines to
/// the backend's report (`windowLog`).
pub fn recent_lines() -> Vec<String> {
    lines().lock().map(|lines| lines.iter().cloned().collect()).unwrap_or_default()
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReportPayload {
    /// The window's log, when it runs in another process than the backend.
    #[serde(default)]
    pub(crate) window_log: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticsReport {
    pub(crate) text: String,
    pub(crate) lines: usize,
}

/// The text of the diagnostics: version, platform, the last panic of a
/// previous run and the recent log.
pub(crate) fn diagnostics_report(_app: &AppHandle, payload: ReportPayload) -> DiagnosticsReport {
    let kept = recent_lines();
    let mut text = format!(
        "Notia {}\nSistema: {} {}\nHilos lógicos: {}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map(|count| count.get()).unwrap_or(0),
    );
    if let Some(panic) = DATA_DIR.get().and_then(|folder| std::fs::read_to_string(folder.join(PANIC_FILE)).ok()) {
        text.push_str("\nÚltimo cierre por error:\n");
        text.push_str(&panic);
    }
    text.push_str("\nRegistro reciente:\n");
    for line in &kept {
        text.push_str(line);
        text.push('\n');
    }
    let window = &payload.window_log[payload.window_log.len().saturating_sub(KEPT_LINES)..];
    if !window.is_empty() {
        text.push_str("\nRegistro de la ventana:\n");
        for line in window {
            // Scrubbed again: the window's text is input here.
            text.push_str(&scrub(line));
            text.push('\n');
        }
    }
    DiagnosticsReport { text, lines: kept.len() + window.len() }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveDiagnosticsPayload {
    pub(crate) library_id: String,
    #[serde(default)]
    pub(crate) window_log: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedDiagnostics {
    pub(crate) path: String,
}

/// Writes the diagnostics as a text file of the library, where the person
/// finds it (and, on a copy, the host gets it with the next sync).
pub(crate) fn diagnostics_save(app: &AppHandle, payload: SaveDiagnosticsPayload) -> Result<SavedDiagnostics, BackendError> {
    let report = diagnostics_report(app, ReportPayload { window_log: payload.window_log });
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let path = format!("{LIBRARY_FOLDER}/notia-{}-{stamp}.txt", std::env::consts::OS);
    let locator = DocumentLocatorDto::new(&payload.library_id, &path, None, None)?;
    let registry = app.state::<crate::library_registry::LibraryBindingRegistry>();
    let picker = app.state::<crate::mobile_directory_picker::AndroidDirectoryPickerState>();
    let adapter = crate::filesystem::adapter::TauriFilesystemDocumentAdapter::for_library(registry.inner(), &payload.library_id, picker.inner())?;
    adapter.upsert_text_locator(&locator, &report.text).map_err(|error| {
        BackendError::new(BackendErrorCode::Storage, format!("No se pudo guardar el diagnóstico: {}", error.message), true)
    })?;
    Ok(SavedDiagnostics { path })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_never_keep_private_addresses() {
        let line = scrub("abrió content://com.android.externalstorage.documents/tree/primary%3ANotas y file:///data/x \"ok\"");
        assert!(!line.contains("primary"));
        assert!(!line.contains("/data/x"));
        assert!(line.contains("content://…"));
        assert!(line.contains("file://…"));
        assert!(line.ends_with("\"ok\""));
    }

    #[test]
    fn the_window_log_joins_the_report_without_private_addresses() {
        let app = crate::host::AppContext::new(crate::host::AppPaths::new(None, None), crate::host::HostPorts::default());
        let alone = diagnostics_report(&app, ReportPayload::default());
        assert!(!alone.text.contains("Registro de la ventana"));
        let joined = diagnostics_report(&app, ReportPayload { window_log: vec!["WARN abrió content://x/tree/secreto".into()] });
        assert!(joined.text.contains("Registro de la ventana:\nWARN abrió content://…"));
        assert!(!joined.text.contains("secreto"));
        assert_eq!(joined.lines, alone.lines + 1);
    }

    #[test]
    fn long_lines_are_cut() {
        let line = scrub(&"á".repeat(2000));
        assert!(line.len() <= MAX_LINE + 4);
    }
}
