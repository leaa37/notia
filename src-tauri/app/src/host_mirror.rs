//! The copy a client keeps of its host's library, which is the library the
//! client works on.
//!
//! - **Always on the copy.** The window of a client opens the copy as a
//!   library of this device (`open_copy`), whether the host answers or not:
//!   notes, files and the database change here, and the AI and speech
//!   recognition are local.
//! - **Synced in the background** whenever the host answers and accepts
//!   the Owner's session: the monitor of `host_client` starts a sync on
//!   every check (`sync_in_background`), with the rules of `mirror_sync`
//!   and the commands of `host_sync`. The window never waits for it.
//! - **Both sides change**: the last modified file wins, and in the
//!   database the last change of each row wins (`sync_outbox`), whatever
//!   device made it. What changed on this device travels first. After a
//!   sync that brought changes, the window is told to read them again.
//!
//! The database file never travels. The first time, the copy builds its
//! database from the host's rows, page by page, and replaces its rows in
//! one transaction; after that it pushes its outbox (purged once the host
//! confirms it) and pulls the host's feed after the last change it took.
//! The window keeps working on the copy's database meanwhile (WAL).
//!
//! Where the copy lives (`CopyStore`): on Windows and Linux in the app data
//! folder (`mirror/<library>/<name>`); on Android the files in a folder the
//! person chooses (a SAF tree), because Android libraries are SAF folders,
//! and the database in the app's private storage. The record of the last
//! sync stays in the app data folder, and a mark in the copy
//! (`.notia/notia-copy.json`) keeps another library from mixing in.
//!
//! The first copy of a library can take minutes on a phone. The record is
//! saved as the sync goes (`Pass::save`), with each file as the copy's
//! folder has it after writing it, so a sync cut short (the app closed or
//! was frozen) goes on where it stopped instead of starting over. While a
//! long sync runs, Android keeps the process going with a foreground
//! service (`KeepRunning`), and the status shows how far it went.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::backend::mirror_sync::{both_changed, plan_with_clock, FileStamp, SyncAction, SyncBase, COPY_MARK_PATH};
use crate::backend::{BackendError, BackendErrorCode};
use crate::host::{AppHandle, Emitter, Manager};
use crate::host_sync::{
    delete_synced, synced_files, synced_target, write_synced, DatabaseChanges, DatabasePushReply, DatabaseSnapshot, SyncFile,
    SyncManifest, MAX_ROW_CHANGES, MAX_SYNC_UPLOAD_BYTES,
};

/// Event of the interface after each sync of the copy.
pub(crate) const COPY_EVENT: &str = "notia:copy-sync";
const DIRECTORY: &str = "mirror";
const CURRENT_FILE: &str = "current.json";
/// Mark of a copy, with the host library it belongs to.
const MARK_PATH: &str = COPY_MARK_PATH;
/// Version of the database exchange: a copy recorded with an older one
/// builds its database again from the host's rows (after pushing what it
/// changed). 2: outbox and feed (`sync_outbox`).
const DATABASE_PROTOCOL: u32 = 2;
/// How often a running sync saves its record and shows how far it went.
const SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
/// A sync with at least this many files keeps an Android process running
/// with the window hidden; shorter ones end in a few seconds.
const LONG_SYNC_FILES: usize = 20;

#[derive(Default)]
pub(crate) struct MirrorState {
    sync: tokio::sync::Mutex<()>,
    /// A sync of `sync_in_background` runs.
    background: AtomicBool,
    /// A sync was asked while another ran: it runs again when it ends, so
    /// no change waits for the next check of the host.
    rerun: AtomicBool,
    /// The running sync moves files or the database (not only compares).
    transferring: AtomicBool,
    /// Files done and to do of the running sync.
    progress: Mutex<Option<(usize, usize)>>,
    /// The copy is open as a library of this device.
    open: AtomicBool,
    /// Android, where listing a SAF folder is slow: how many library writes
    /// this device had made when the copy was last listed. A sync lists it
    /// again only after a new write; otherwise it trusts the record.
    listed_at: Mutex<Option<u64>>,
    last: Mutex<Option<CopyStatus>>,
}

/// The copy the window works on: its database opens only when it holds
/// the host's tables (`database::open_copy_database_file`).
enum CopyLocation {
    #[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
    Folder(PathBuf),
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    Saf(String),
}

static OPEN_COPY: Mutex<Option<CopyLocation>> = Mutex::new(None);

/// Whether the library at `library_path` is the copy the window works on
/// (Windows, Linux and macOS).
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
pub(crate) fn database_is_copy(library_path: &str) -> bool {
    match OPEN_COPY.lock().ok().as_deref() {
        Some(Some(CopyLocation::Folder(root))) => std::fs::canonicalize(library_path).is_ok_and(|path| &path == root),
        _ => false,
    }
}

/// Whether the SAF library `tree_uri` is the copy the window works on
/// (Android).
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
pub(crate) fn database_uri_is_copy(tree_uri: &str) -> bool {
    matches!(OPEN_COPY.lock().ok().as_deref(), Some(Some(CopyLocation::Saf(uri))) if uri == tree_uri)
}

/// Record of the copy of one library of the host.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyRecord {
    /// Folder of the copy (Windows and Linux).
    #[serde(default)]
    folder: Option<PathBuf>,
    /// SAF folder of the copy (Android); another folder starts over.
    #[serde(default)]
    folder_uri: Option<String>,
    #[serde(default)]
    files: BTreeMap<String, SyncBase>,
    /// When the copy built its database from the host's rows; `None` while
    /// it has none (the copy does not open without it).
    #[serde(default)]
    database_ms: Option<i64>,
    /// The host database the copy follows, and the last change of the
    /// host's feed the copy took (`sync_outbox`).
    #[serde(default)]
    database_id: Option<String>,
    #[serde(default)]
    feed_cursor: i64,
    #[serde(default)]
    database_protocol: u32,
    /// The library of this device the copy opens as.
    #[serde(default)]
    local_library_id: Option<String>,
    /// The library selected on this device before the copy opened, for
    /// going back to it in Host mode.
    #[serde(default)]
    previous_selection: Option<String>,
    /// Position of the host's journal after the last pass that ended
    /// complete: the next pass asks only for what changed after it.
    #[serde(default)]
    files_revision: Option<crate::host_sync::FilesRevision>,
    /// When the last full manifest arrived (ms).
    #[serde(default)]
    full_manifest_ms: Option<i64>,
    /// Position of the journal of the copy's own folder (Windows and Linux)
    /// after the last complete pass: the next one lists only what changed.
    #[serde(default)]
    local_revision: Option<crate::host_sync::FilesRevision>,
    /// When the copy's folder was last listed whole (ms).
    #[serde(default)]
    full_listing_ms: Option<i64>,
}

/// A full manifest at least this often, also with the journal: what the
/// journal could not see (a change while the host was off) still arrives.
const FULL_MANIFEST_EVERY_MS: i64 = 10 * 60 * 1000;

/// The host library this device copies, kept for opening the copy at start.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurrentCopy {
    host_address: String,
    library_id: String,
    library_name: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopyMark {
    host_library_id: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CopyStatus {
    downloaded: usize,
    uploaded: usize,
    deleted: usize,
    /// Rows of the database this device changed that the host took, and
    /// rows the host changed that the copy took.
    rows_uploaded: usize,
    rows_downloaded: usize,
    /// Tables of the rows the copy took, for the views that show them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tables: Vec<String>,
    /// Files renamed or moved on one side and moved the same way on the other.
    #[serde(default)]
    moved: usize,
    /// Files changed on both sides that were merged with overlapping
    /// changes or kept with a conflict copy, and rows of this device that
    /// a newer change replaced (Settings lists them).
    #[serde(default)]
    conflicts: usize,
    /// Files that did not travel (too large, or the host did not give them).
    skipped: Vec<String>,
    at_ms: i64,
    error: Option<String>,
}

impl CopyStatus {
    /// Adds what one transfer counted.
    fn count(&mut self, other: CopyStatus) {
        self.downloaded += other.downloaded;
        self.uploaded += other.uploaded;
        self.deleted += other.deleted;
        self.moved += other.moved;
        self.conflicts += other.conflicts;
        self.skipped.extend(other.skipped);
    }
}

fn storage(message: &str) -> BackendError {
    BackendError::new(BackendErrorCode::Storage, message, true)
}

fn unavailable(message: &str) -> BackendError {
    BackendError::new(BackendErrorCode::Unsupported, message, false)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default()
}

fn directory(app: &AppHandle) -> Result<PathBuf, BackendError> {
    app.path()
        .app_data_dir()
        .map(|directory| directory.join(DIRECTORY))
        .map_err(|_| storage("No se encontró la carpeta de datos de Notia."))
}

/// A name that is safe as a single folder name.
fn folder_name(text: &str, fallback: &str) -> String {
    let name: String = text
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .collect::<String>()
        .trim()
        .trim_matches('.')
        .chars()
        .take(80)
        .collect();
    if name.is_empty() { fallback.to_string() } else { name }
}

fn record_path(app: &AppHandle, library_id: &str) -> Result<PathBuf, BackendError> {
    Ok(directory(app)?.join(format!("{}.json", folder_name(library_id, "biblioteca"))))
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), BackendError> {
    let failed = || storage("No se pudo guardar el estado de la copia.");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| failed())?;
    }
    let text = serde_json::to_string_pretty(value).map_err(|_| failed())?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text).map_err(|_| failed())?;
    std::fs::rename(&temporary, path).map_err(|_| failed())
}

fn state(app: &AppHandle) -> Option<crate::host::State<'static, MirrorState>> {
    app.try_state::<MirrorState>()
}

/// Whether this device keeps a copy of its host's library: every client does.
fn keeps_copy(app: &AppHandle) -> bool {
    crate::connection::is_client(app)
}

/// Id and name of the host library this device copied last.
pub(crate) fn copied_library(app: &AppHandle) -> Option<(String, String)> {
    let current: CurrentCopy = read_json(&directory(app).ok()?.join(CURRENT_FILE));
    (!current.library_id.is_empty()).then_some((current.library_id, current.library_name))
}

/// The last sync, for Settings and the window.
pub(crate) fn last_status(app: &AppHandle) -> Option<CopyStatus> {
    state(app).and_then(|state| state.last.lock().ok().and_then(|last| last.clone()))
}

/// Whether a sync is moving files or the database right now.
pub(crate) fn is_transferring(app: &AppHandle) -> bool {
    state(app).is_some_and(|state| state.transferring.load(Ordering::SeqCst))
}

/// Files done and to do of the running sync.
pub(crate) fn progress(app: &AppHandle) -> Option<(usize, usize)> {
    state(app).and_then(|state| state.progress.lock().ok().and_then(|progress| *progress))
}

/// Files that did not travel in the last sync (they are tried again).
pub(crate) fn last_skipped(app: &AppHandle) -> usize {
    last_status(app).map_or(0, |status| status.skipped.len())
}

/// The error of the last sync, when it failed.
pub(crate) fn last_error(app: &AppHandle) -> Option<String> {
    last_status(app).and_then(|status| status.error)
}

/// Whether this device has a copy of its host's library to open: synced at
/// least once with the saved host, with its database.
pub(crate) fn copy_ready(app: &AppHandle) -> bool {
    if !keeps_copy(app) {
        return false;
    }
    let Ok(directory) = directory(app) else {
        return false;
    };
    let current: CurrentCopy = read_json(&directory.join(CURRENT_FILE));
    if current.library_id.is_empty() || current.host_address != crate::connection::settings(app).host_address {
        return false;
    }
    let Ok(record_file) = record_path(app, &current.library_id) else {
        return false;
    };
    let record: CopyRecord = read_json(&record_file);
    record.database_ms.is_some() && copy_folder_exists(app, &record)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn copy_folder_exists(_app: &AppHandle, record: &CopyRecord) -> bool {
    record.folder.as_ref().is_some_and(|folder| folder.is_dir())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn copy_folder_exists(app: &AppHandle, record: &CopyRecord) -> bool {
    crate::connection::settings(app).copy_folder.is_some_and(|folder| record.folder_uri.as_deref() == Some(folder.uri.as_str()))
}

// ---------- Where the copy lives ----------

/// The folder of the copy and how its files are read and written.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
enum CopyStore {
    /// A folder of the app data (Windows and Linux), by canonical path.
    Folder(PathBuf),
    /// The SAF folder the person chose (Android). Its tree URI is kept as
    /// received; files resolve to their own document URIs. `folders`
    /// remembers the document URI of each folder written in this sync, so
    /// a file is created with one query instead of one per folder.
    Saf { tree_uri: String, folders: Mutex<BTreeMap<String, String>> },
}

fn copy_read_error() -> BackendError {
    storage("No se pudo leer un archivo de la copia.")
}

fn copy_write_error() -> BackendError {
    storage("No se pudo guardar un archivo en la copia.")
}

impl CopyStore {
    /// Files of the copy that travel, with their size and time.
    fn list(&self, app: &AppHandle) -> Result<BTreeMap<String, FileStamp>, BackendError> {
        match self {
            Self::Folder(root) => Ok(synced_files(root)?.into_iter().map(|file| (file.path, file.stamp)).collect()),
            Self::Saf { tree_uri, .. } => saf::list(app, tree_uri),
        }
    }

    fn read(&self, app: &AppHandle, path: &str) -> Result<Vec<u8>, BackendError> {
        match self {
            Self::Folder(root) => std::fs::read(synced_target(root, path)?).map_err(|_| copy_read_error()),
            Self::Saf { tree_uri, .. } => saf::read(app, tree_uri, path)?.ok_or_else(copy_read_error),
        }
    }

    /// Writes a file that travels (a desktop folder keeps the host's time)
    /// and returns it as the folder has it now, when the folder says.
    fn write(&self, app: &AppHandle, path: &str, bytes: &[u8], modified_ms: i64) -> Result<Option<FileStamp>, BackendError> {
        match self {
            Self::Folder(root) => write_synced(&synced_target(root, path)?, bytes, modified_ms).map(Some),
            Self::Saf { tree_uri, folders } => {
                crate::host_sync::check_synced_path(path)?;
                saf::write(app, tree_uri, folders, path, bytes)
            }
        }
    }

    fn delete(&self, app: &AppHandle, path: &str) -> Result<(), BackendError> {
        match self {
            Self::Folder(root) => delete_synced(root, &synced_target(root, path)?),
            Self::Saf { tree_uri, .. } => {
                crate::host_sync::check_synced_path(path)?;
                saf::delete(app, tree_uri, path)
            }
        }
    }

    /// Where the copy's database lives: in the copy's folder on Windows and
    /// Linux, in the app's private storage on Android.
    fn database_path(&self, app: &AppHandle) -> Result<PathBuf, BackendError> {
        match self {
            Self::Folder(root) => Ok(root.join(".notia").join("notia.db")),
            Self::Saf { tree_uri, .. } => saf::database_path(app, tree_uri),
        }
    }

    /// The copy's database, writable, when it holds the host's tables.
    fn open_database(&self, app: &AppHandle) -> Result<rusqlite::Connection, String> {
        match self {
            Self::Folder(root) => crate::database::open_copy_database_file(&root.join(".notia").join("notia.db")),
            Self::Saf { tree_uri, .. } => saf::open_database(app, tree_uri),
        }
    }

    /// The host library the copy belongs to, when marked.
    fn mark(&self, app: &AppHandle) -> Option<String> {
        let bytes = match self {
            Self::Folder(root) => std::fs::read(root.join(".notia").join("notia-copy.json")).ok()?,
            Self::Saf { tree_uri, .. } => saf::read(app, tree_uri, MARK_PATH).ok()??,
        };
        let mark: CopyMark = serde_json::from_slice(&bytes).ok()?;
        (!mark.host_library_id.is_empty()).then_some(mark.host_library_id)
    }

    fn write_mark(&self, app: &AppHandle, host_library_id: &str) -> Result<(), BackendError> {
        let text = serde_json::to_vec(&CopyMark { host_library_id: host_library_id.to_string() }).map_err(|_| copy_write_error())?;
        match self {
            Self::Folder(root) => std::fs::write(root.join(".notia").join("notia-copy.json"), text).map_err(|_| copy_write_error()),
            Self::Saf { tree_uri, folders } => saf::write(app, tree_uri, folders, MARK_PATH, &text).map(|_| ()),
        }
    }

    /// The folder changed: what shows it again reads it fresh.
    fn changed(&self, app: &AppHandle) {
        if let Self::Saf { tree_uri, .. } = self {
            saf::changed(app, tree_uri);
        }
    }
}

/// The copy's folder for this device, starting the record over when the
/// person chose another folder.
fn copy_store(app: &AppHandle, record: &mut CopyRecord, library_id: &str, library_name: &str) -> Result<CopyStore, BackendError> {
    if cfg!(target_os = "android") {
        let folder = crate::connection::settings(app)
            .copy_folder
            .ok_or_else(|| unavailable("Elegí la carpeta de la copia en Configuraciones → General."))?;
        if record.folder_uri.as_deref() != Some(folder.uri.as_str()) {
            *record = CopyRecord { folder_uri: Some(folder.uri.clone()), ..CopyRecord::default() };
        }
        return Ok(CopyStore::Saf { tree_uri: folder.uri, folders: Mutex::default() });
    }
    let folder = match &record.folder {
        Some(folder) => folder.clone(),
        None => directory(app)?.join(folder_name(library_id, "biblioteca")).join(folder_name(library_name, "Biblioteca")),
    };
    std::fs::create_dir_all(folder.join(".notia")).map_err(|_| storage("No se pudo crear la carpeta de la copia."))?;
    let root = std::fs::canonicalize(&folder).map_err(|_| storage("No se pudo abrir la carpeta de la copia."))?;
    record.folder = Some(folder);
    Ok(CopyStore::Folder(root))
}

// ---------- Sync ----------

/// Brings the copy and the host's library in line (see the module).
pub(crate) async fn sync(app: &AppHandle) -> Result<CopyStatus, BackendError> {
    if !keeps_copy(app) {
        return Err(unavailable("Este equipo no guarda una copia de la biblioteca del host."));
    }
    let state = state(app).ok_or_else(|| unavailable("La copia no está disponible."))?;
    let _guard = state.sync.lock().await;
    let (library_id, library_name) = crate::host_client::served_library(app)
        .ok_or_else(|| unavailable("Todavía no se sabe qué biblioteca comparte el host."))?;
    let result = sync_library(app, &state, &library_id, &library_name).await;
    state.transferring.store(false, Ordering::SeqCst);
    if let Ok(mut progress) = state.progress.lock() {
        *progress = None;
    }
    let status = match &result {
        Ok(status) => status.clone(),
        Err(error) => CopyStatus { at_ms: now_ms(), error: Some(error.message.clone()), ..CopyStatus::default() },
    };
    if let Ok(mut last) = state.last.lock() {
        *last = Some(status.clone());
    }
    let _ = app.emit(COPY_EVENT, &status);
    announce_changes(app, &status);
    crate::client_status::refresh(app);
    result
}

fn note_tables(status: &mut CopyStatus, tables: &[String]) {
    for table in tables {
        if !status.tables.contains(table) {
            status.tables.push(table.clone());
        }
    }
}

/// The window reads again what a sync changed in the copy it works on:
/// the files of the explorer and the modules that show the database.
fn announce_changes(app: &AppHandle, status: &CopyStatus) {
    if !is_open(app) {
        return;
    }
    if status.downloaded + status.deleted > 0 {
        let _ = app.emit(crate::filesystem::watch::LIBRARY_TREE_CHANGED_EVENT, serde_json::Value::Null);
    }
    if status.rows_downloaded > 0 {
        announce_tables(app, &status.tables);
    }
}

/// Event with the tables whose rows changed by a sync, for every view that
/// shows them (`notia:data-changed { tables }`).
pub(crate) const DATA_CHANGED_EVENT: &str = "notia:data-changed";

/// Tells the window which tables a sync changed: one event with all of
/// them, and the events Finanzas, Agenda and Rutina already listened to
/// when one of theirs is among them. An empty list means «unknown»: every
/// view reads again.
pub(crate) fn announce_tables(app: &AppHandle, tables: &[String]) {
    let _ = app.emit(DATA_CHANGED_EVENT, serde_json::json!({ "tables": tables }));
    let touches = |prefixes: &[&str]| tables.is_empty() || tables.iter().any(|table| prefixes.iter().any(|prefix| table.starts_with(prefix)));
    if touches(&["finance_"]) {
        let _ = app.emit(crate::finance::FINANCE_DATA_CHANGED_EVENT, ());
    }
    if touches(&["agenda_", "calendar_"]) {
        let _ = app.emit(crate::agenda_tools::AGENDA_DATA_CHANGED_EVENT, ());
    }
    if touches(&["routine_"]) {
        let _ = app.emit(crate::routine::ROUTINE_DATA_CHANGED_EVENT, ());
    }
}

/// Whether a sync of the copy runs now: what it writes into the copy is
/// not a change of this device.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
pub(crate) fn is_syncing(app: &AppHandle) -> bool {
    state(app).is_some_and(|state| state.background.load(Ordering::SeqCst))
}

/// Whether the window works on the copy now.
pub(crate) fn is_open(app: &AppHandle) -> bool {
    state(app).is_some_and(|state| state.open.load(Ordering::SeqCst))
}

/// Starts a sync on its own thread, unless one already runs: the window
/// and the monitor of the host never wait for it.
pub(crate) fn sync_in_background(app: &AppHandle) {
    if !keeps_copy(app) {
        return;
    }
    let Some(state) = state(app) else {
        return;
    };
    if state.background.swap(true, Ordering::SeqCst) {
        state.rerun.store(true, Ordering::SeqCst);
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("notia-copy-sync".into()).spawn(move || {
        crate::host::threads::lower_priority();
        crate::sync_signal::mute_this_thread();
        loop {
            if let Some(state) = self::state(&app) {
                state.rerun.store(false, Ordering::SeqCst);
            }
            if let Err(error) = crate::host::async_runtime::block_on(sync(&app)) {
                log::warn!("[notia:copy] the copy did not sync: {}", error.message);
            }
            let Some(state) = self::state(&app) else { return };
            if state.rerun.swap(false, Ordering::SeqCst) {
                continue;
            }
            state.background.store(false, Ordering::SeqCst);
            // A request that arrived right before the flag dropped.
            if !(state.rerun.load(Ordering::SeqCst) && !state.background.swap(true, Ordering::SeqCst)) {
                return;
            }
        }
    });
    if spawned.is_err() {
        state.background.store(false, Ordering::SeqCst);
        log::error!("[notia:copy] the sync of the copy did not start");
    }
}

async fn sync_library(app: &AppHandle, state: &MirrorState, library_id: &str, library_name: &str) -> Result<CopyStatus, BackendError> {
    // A computer tells the host how much it processes, for deciding which
    // one runs the library's services (`device_role`); Android never does.
    let device = cfg!(not(any(target_os = "android", target_os = "ios"))).then(|| crate::device_role::local_power(app));
    let record_file = record_path(app, library_id)?;
    let mut record: CopyRecord = read_json(&record_file);
    let pass_started = now_ms();
    // Only a record with its files can stand for the files the journal
    // does not mention.
    let since = record
        .files_revision
        .clone()
        .filter(|_| !record.files.is_empty() && record.full_manifest_ms.is_some_and(|at| pass_started - at < FULL_MANIFEST_EVERY_MS));
    let payload = json!({ "payload": { "libraryId": library_id, "device": device, "since": since } });
    let manifest: SyncManifest = crate::host_client::call_host(app, "host_sync_manifest", payload).await?;
    crate::device_role::note_synced(app);
    // A library the host gave a new id goes on from its copy (see
    // `adopt_previous_record`).
    let adopted = if record.database_ms.is_none() && record.files.is_empty() {
        adopt_previous_record(app, library_id, library_name, manifest.database_id.as_deref(), &mut record, &record_file)?
    } else {
        None
    };
    let store = copy_store(app, &mut record, library_id, library_name)?;
    let mut mark = store.mark(app);
    if mark.as_deref().is_some_and(|mark| mark != library_id) {
        if mark != adopted {
            return Err(unavailable("La carpeta de la copia tiene la copia de otra biblioteca: elegí otra en Configuraciones → General."));
        }
        store.write_mark(app, library_id)?;
        mark = Some(library_id.to_string());
    }

    // The copy is listed when this device may have changed it (desktop
    // always; Android after a write of this device since the last listing).
    let writes = saf::local_writes();
    let scan = cfg!(not(target_os = "android")) || state.listed_at.lock().map_or(true, |listed| *listed != Some(writes));
    let mut local_position = None;
    let local: BTreeMap<String, FileStamp> = if scan {
        let (mut listed, position) = list_copy(&store, app, &mut record, pass_started)?;
        local_position = position;
        fill_unknown_times(app, &store, library_id, &record, &mut listed);
        listed
    } else {
        record.files.iter().map(|(path, base)| (path.clone(), base.local)).collect()
    };
    let remote = remote_files(&record, &manifest);
    if manifest.scopes.is_none() {
        record.full_manifest_ms = Some(pass_started);
    }
    let paths: BTreeSet<String> = record.files.keys().chain(local.keys()).chain(remote.keys()).cloned().collect();

    // What changed on this device travels first: the other devices see it
    // as soon as possible. Then the database (the copy opens only with it:
    // the sign-in reads the Owner from it) and last what the host changed.
    let mut plans: Vec<(String, SyncAction)> = paths
        .into_iter()
        .map(|path| {
            let action = plan_with_clock(record.files.get(&path), local.get(&path), remote.get(&path), crate::host_client::clock_offset_ms());
            (path, action)
        })
        .filter(|(_, action)| *action != SyncAction::Keep)
        .collect();
    // Renames travel as moves, so an edit the other side made to the old
    // path follows the file instead of bringing the old one back.
    let mut moved = CopyStatus::default();
    let mut unstamped = Vec::new();
    let moves = find_moves(&record, &local, &remote);
    if !moves.is_empty() {
        let done = apply_moves(app, &store, library_id, &moves, &local, &remote, &mut record, &mut moved, &mut unstamped).await?;
        plans.retain(|(path, _)| !done.contains(path));
    }
    // Within each direction, notes and other small text first: a note
    // arrives before its photos.
    plans.sort_by_key(|(path, action)| (!is_outgoing(*action), !is_text_path(path)));
    let host_database = manifest.database.is_some();
    // A copy without the database, or recorded with an older exchange,
    // builds it from the host's rows.
    let snapshot_due = host_database
        && (record.database_ms.is_none() || record.database_id.is_none() || record.database_protocol != DATABASE_PROTOCOL);
    let first_database = snapshot_due && record.database_ms.is_none();
    if !plans.is_empty() || snapshot_due {
        state.transferring.store(true, Ordering::SeqCst);
        if let Ok(mut progress) = state.progress.lock() {
            *progress = Some((0, plans.len()));
        }
        crate::client_status::refresh(app);
    }
    // Files changed on both sides: reconciled instead of only keeping the newest.
    let conflicted: BTreeSet<String> = plans
        .iter()
        .filter(|(path, _)| both_changed(record.files.get(path), local.get(path), remote.get(path)))
        .map(|(path, _)| path.clone())
        .collect();
    let _running = (plans.len() >= LONG_SYNC_FILES || first_database).then(|| KeepRunning::begin(app));
    let (outgoing, incoming) = plans.split_at(plans.partition_point(|(_, action)| is_outgoing(*action)));

    let mut pass = Pass {
        app,
        state,
        store: &store,
        library_id,
        host_root: &manifest.root,
        local: &local,
        remote: &remote,
        conflicted: &conflicted,
        record: &mut record,
        record_file: &record_file,
        status: CopyStatus::default(),
        downloaded: Vec::new(),
        failure: None,
        done: 0,
        total: plans.len(),
        saved_at: std::time::Instant::now(),
    };
    pass.status.count(moved);
    pass.downloaded.extend(unstamped);
    pass.run(outgoing).await;
    if pass.failure.is_none() && host_database {
        match sync_database(app, &store, library_id, pass.record, &mut pass.status).await {
            // With the database recorded, the copy opens even if the rest
            // of this sync is cut short.
            Ok(()) => pass.save(),
            Err(error) if connection_lost(&error) => pass.failure = Some(error),
            // The files still travel; the database is tried again next time.
            Err(error) => {
                log::error!("[notia:copy] the database of the copy did not sync: {}", error.message);
                pass.status.error = Some(error.message);
            }
        }
    }
    // Notes, the configuration and the agent's files first; once they and
    // the database are here, a first copy opens (`copy_ready`) while the
    // images and attachments keep arriving in this same pass.
    let (essential, rest): (Vec<_>, Vec<_>) = incoming.iter().cloned().partition(|(path, _)| is_essential_path(path));
    pass.run(&essential).await;
    if pass.failure.is_none() && pass.record.database_ms.is_some() && !rest.is_empty() {
        pass.save();
        if let Err(error) = mark_ready(app, library_id, library_name) {
            log::warn!("[notia:copy] the copy could not be marked ready: {}", error.message);
        }
        let _ = app.emit(COPY_EVENT, &pass.status);
    }
    pass.run(&rest).await;
    let Pass { mut status, downloaded, mut failure, .. } = pass;

    // What the copy's folder says about the files just written.
    if !downloaded.is_empty() {
        if let Ok(after) = store.list(app) {
            for path in &downloaded {
                if let (Some(stamp), Some(base)) = (after.get(path), record.files.get_mut(path)) {
                    base.local = *stamp;
                }
            }
        }
    }

    if failure.is_none() && mark.is_none() {
        if let Err(error) = store.write_mark(app, library_id) {
            failure = Some(error);
        }
    }
    // Only a pass that left nothing behind moves the journal position; any
    // other asks for everything next time.
    let complete = failure.is_none() && status.skipped.is_empty();
    record.files_revision = if complete { manifest.revision.clone() } else { None };
    record.local_revision = if complete { local_position } else { None };
    if status.downloaded + status.deleted > 0 {
        store.changed(app);
    }
    // What was done stays recorded even when the connection dropped.
    write_json(&record_file, &record)?;
    if let Some(error) = failure {
        return Err(error);
    }
    mark_ready(app, library_id, library_name)?;
    if scan {
        if let Ok(mut listed) = state.listed_at.lock() {
            *listed = Some(writes);
        }
    }
    status.at_ms = now_ms();
    Ok(status)
}

/// The copy's files. On Windows and Linux, after a complete pass and while
/// its folder is watched (the copy is open), only what the folder's journal
/// says changed is listed again, and the rest is taken from the record; the
/// whole folder is listed at least every 10 minutes. Returns the journal's
/// position taken before listing, for the next pass.
fn list_copy(
    store: &CopyStore,
    app: &AppHandle,
    record: &mut CopyRecord,
    now: i64,
) -> Result<(BTreeMap<String, FileStamp>, Option<crate::host_sync::FilesRevision>), BackendError> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let CopyStore::Folder(root) = store {
        let watched = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
        let position = crate::sync_signal::journal_position(&watched)
            .map(|(epoch, revision)| crate::host_sync::FilesRevision { epoch, revision });
        let recent = record.full_listing_ms.is_some_and(|at| now - at < FULL_MANIFEST_EVERY_MS);
        let changed = record
            .local_revision
            .as_ref()
            .filter(|_| recent && !record.files.is_empty())
            .and_then(|since| crate::sync_signal::changed_since(&watched, &since.epoch, since.revision));
        if let Some(scopes) = changed {
            let mut local: BTreeMap<String, FileStamp> = record.files.iter().map(|(path, base)| (path.clone(), base.local)).collect();
            let mut listed = Vec::new();
            for scope in &scopes {
                let folder = format!("{scope}/");
                local.retain(|path, _| path != scope && !path.starts_with(&folder));
                crate::host_sync::files_under(root, scope, &mut listed)?;
            }
            local.extend(listed.into_iter().map(|file| (file.path, file.stamp)));
            return Ok((local, position));
        }
        record.full_listing_ms = Some(now);
        return Ok((store.list(app)?, position));
    }
    let _ = (now, record);
    Ok((store.list(app)?, None))
}

/// The host's files as this pass sees them: the whole manifest, or the
/// last known ones (the record's) with the changed scopes replaced by what
/// is under them now.
fn remote_files(record: &CopyRecord, manifest: &SyncManifest) -> BTreeMap<String, FileStamp> {
    let Some(scopes) = &manifest.scopes else {
        return manifest.files.iter().map(|file| (file.path.clone(), file.stamp)).collect();
    };
    let mut remote: BTreeMap<String, FileStamp> = record.files.iter().map(|(path, base)| (path.clone(), base.remote)).collect();
    for scope in scopes {
        let folder = format!("{scope}/");
        remote.retain(|path, _| path != scope && !path.starts_with(&folder));
    }
    remote.extend(manifest.files.iter().map(|file| (file.path.clone(), file.stamp)));
    remote
}

/// When the host gives its library a new id (its catalog was made again:
/// the library keeps its folder and its database), the copy made under the
/// old id goes on under the new one, with what it had synced and what it
/// changed meanwhile, instead of being refused as another library's copy or
/// copied again from scratch. `current.json` says which library this
/// device copied last, and the record of that copy says which host
/// database it follows: the same database is the same library. A copy from
/// before the row log has no database id; it is the same library when the
/// host and the library's name are the same. Returns the old id.
fn adopt_previous_record(
    app: &AppHandle,
    library_id: &str,
    library_name: &str,
    host_database_id: Option<&str>,
    record: &mut CopyRecord,
    record_file: &Path,
) -> Result<Option<String>, BackendError> {
    let directory = directory(app)?;
    let current: CurrentCopy = read_json(&directory.join(CURRENT_FILE));
    if current.library_id.is_empty() || current.library_id == library_id {
        return Ok(None);
    }
    let previous_file = record_path(app, &current.library_id)?;
    let previous: CopyRecord = read_json(&previous_file);
    let host_address = crate::connection::settings(app).host_address;
    let same_library = match (&previous.database_id, host_database_id) {
        (Some(copied), Some(host)) => copied == host,
        (None, _) => previous.database_ms.is_some() && current.host_address == host_address && current.library_name == library_name,
        (Some(_), None) => false,
    };
    if !same_library {
        return Ok(None);
    }
    *record = previous;
    write_json(record_file, record)?;
    let _ = std::fs::remove_file(&previous_file);
    // The copy opens under the new id from now on.
    let next = CurrentCopy { host_address, library_id: library_id.to_string(), library_name: current.library_name };
    write_json(&directory.join(CURRENT_FILE), &next)?;
    log::warn!("[notia:copy] the copy goes on under the new id the host gave the library");
    Ok(Some(current.library_id))
}

/// Whether `error` means the host stopped answering (the sync stops) rather
/// than one file failing (it is skipped).
fn connection_lost(error: &BackendError) -> bool {
    matches!(error.code, BackendErrorCode::ProviderUnavailable | BackendErrorCode::Unauthorized | BackendErrorCode::Forbidden)
}

/// A file renamed or moved on one side since the last sync.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Move {
    from: String,
    to: String,
    /// Renamed on this device (the host moves its file); otherwise renamed
    /// on the host (the copy moves its file).
    outgoing: bool,
}

/// Renames since the last sync: a file gone from its old path on one side
/// and a new one on that same side with the very same size and time (a
/// rename keeps them), that the other side does not have. Ambiguous
/// matches (several files alike) and empty files are left as they are:
/// they travel as a deletion and a new file, as before.
fn find_moves(record: &CopyRecord, local: &BTreeMap<String, FileStamp>, remote: &BTreeMap<String, FileStamp>) -> Vec<Move> {
    let mut moves = Vec::new();
    let mut used = BTreeSet::new();
    for outgoing in [true, false] {
        let side = if outgoing { local } else { remote };
        let gone: Vec<(&String, FileStamp)> = record
            .files
            .iter()
            .filter(|(path, _)| !side.contains_key(*path) && !used.contains(*path))
            .map(|(path, base)| (path, if outgoing { base.local } else { base.remote }))
            .filter(|(_, stamp)| stamp.size > 0)
            .collect();
        let new: Vec<(&String, &FileStamp)> = side
            .iter()
            .filter(|(path, _)| !record.files.contains_key(*path))
            .filter(|(path, _)| if outgoing { !remote.contains_key(*path) } else { !local.contains_key(*path) })
            .collect();
        for (from, stamp) in &gone {
            let matches: Vec<&&String> = new.iter().filter(|(_, candidate)| **candidate == *stamp).map(|(path, _)| path).collect();
            let alike = gone.iter().filter(|(_, other)| other == stamp).count();
            if matches.len() == 1 && alike == 1 && !used.contains(*matches[0]) {
                used.insert((*from).clone());
                used.insert((**matches[0]).clone());
                moves.push(Move { from: (*from).clone(), to: (**matches[0]).clone(), outgoing });
            }
        }
    }
    moves
}

/// Applies `moves` and records them; returns the paths they took care of.
/// A move the other side cannot make (the file is not there, or the new
/// name is taken) is left to the plain transfers.
#[allow(clippy::too_many_arguments)]
async fn apply_moves(
    app: &AppHandle,
    store: &CopyStore,
    library_id: &str,
    moves: &[Move],
    local: &BTreeMap<String, FileStamp>,
    remote: &BTreeMap<String, FileStamp>,
    record: &mut CopyRecord,
    status: &mut CopyStatus,
    unstamped: &mut Vec<String>,
) -> Result<BTreeSet<String>, BackendError> {
    let mut done = BTreeSet::new();
    for Move { from, to, outgoing } in moves {
        let Some(base) = record.files.get(from).copied() else { continue };
        let next = if *outgoing {
            let Some(local_to) = local.get(to).copied() else { continue };
            let payload = json!({ "payload": { "libraryId": library_id, "from": from, "to": to } });
            match crate::host_client::call_host::<SyncFile>(app, "host_sync_move", payload).await {
                Ok(written) => {
                    // The host had changed the old file: its version is now at
                    // the new path, and the next sync brings it down.
                    let host_changed = remote.get(from).is_some_and(|stamp| *stamp != base.remote);
                    let remote_base = if host_changed { base.remote } else { written.stamp };
                    SyncBase { remote: remote_base, local: local_to }
                }
                Err(error) if connection_lost(&error) => return Err(error),
                Err(_) => continue,
            }
        } else {
            let Some(remote_to) = remote.get(to).copied() else { continue };
            // The copy's file goes to the new path, with what this device
            // changed in it; the next sync takes that change up.
            let Ok(bytes) = store.read(app, from) else { continue };
            let written = store.write(app, to, &bytes, remote_to.modified_ms)?;
            store.delete(app, from)?;
            let changed_here = local.get(from).is_some_and(|stamp| *stamp != base.local);
            if written.is_none() && !changed_here {
                unstamped.push(to.clone());
            }
            let local_base = if changed_here { FileStamp { size: 0, modified_ms: 0 } } else { written.unwrap_or(remote_to) };
            SyncBase { remote: remote_to, local: local_base }
        };
        if let Some(content) = read_base(app, library_id, from) {
            keep_base(app, library_id, to, content.as_bytes());
        }
        forget_base(app, library_id, from);
        record.files.remove(from);
        record.files.insert(to.clone(), next);
        status.moved += 1;
        done.insert(from.clone());
        done.insert(to.clone());
        log::info!("[notia:copy] a file renamed on {} moved on the other side", if *outgoing { "this device" } else { "the host" });
    }
    if !done.is_empty() {
        store.changed(app);
    }
    Ok(done)
}

/// The sync of an Android copy lost its folder: Android no longer lets
/// Notia use it (the permission was revoked, or the folder was removed).
pub(crate) const COPY_FOLDER_LOST: &str =
    "Android ya no deja a Notia usar la carpeta de la copia. Elegila de nuevo en Configuraciones → General → «Elegir carpeta».";

/// Whether a storage failure says the folder's permission is gone.
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
pub(crate) fn permission_lost(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("securityexception")
        || lower.contains("permission denial")
        || (lower.contains("permiso") && lower.contains("revocad"))
}

/// Files a provider listed without a time (some SAF providers do not say
/// it): with the same size they would look unchanged even after an edit.
/// A text whose synced content is kept is compared by content; anything
/// else keeps the time of the last sync.
fn fill_unknown_times(app: &AppHandle, store: &CopyStore, library_id: &str, record: &CopyRecord, local: &mut BTreeMap<String, FileStamp>) {
    for (path, stamp) in local.iter_mut() {
        if stamp.modified_ms != 0 {
            continue;
        }
        let Some(base) = record.files.get(path) else { continue };
        let same = match read_base(app, library_id, path) {
            Some(content) => store.read(app, path).map(|bytes| bytes == content.as_bytes()).unwrap_or(true),
            None => stamp.size == base.local.size,
        };
        stamp.modified_ms = if same { base.local.modified_ms } else { now_ms() };
    }
}

/// Writes a file into this device's copy, where the next sync takes it to
/// the host (a meeting's audio for the computer's final pass).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn write_into_copy(app: &AppHandle, path: &str, bytes: &[u8]) -> Result<(), BackendError> {
    let current: CurrentCopy = read_json(&directory(app)?.join(CURRENT_FILE));
    if current.library_id.is_empty() {
        return Err(unavailable("Este equipo todavía no tiene una copia de la biblioteca."));
    }
    let mut record: CopyRecord = read_json(&record_path(app, &current.library_id)?);
    let store = copy_store(app, &mut record, &current.library_id, &current.library_name)?;
    store.write(app, path, bytes, now_ms())?;
    sync_in_background(app);
    Ok(())
}

/// The copy of `library_id` opens on this device from now on (`copy_ready`).
fn mark_ready(app: &AppHandle, library_id: &str, library_name: &str) -> Result<(), BackendError> {
    let current = CurrentCopy {
        host_address: crate::connection::settings(app).host_address,
        library_id: library_id.to_string(),
        library_name: library_name.to_string(),
    };
    write_json(&directory(app)?.join(CURRENT_FILE), &current)
}

/// What a copy needs to open: notes and other text, the library's
/// configuration (`.notia`) and the agent's files (`.agent`). Images and
/// attachments can arrive after.
fn is_essential_path(path: &str) -> bool {
    is_text_path(path) || path.starts_with(".notia/") || path.starts_with(".agent/")
}

/// Files moved at the same time in a sync: the waits for the network
/// overlap, and a slow one never holds the rest.
const PARALLEL_TRANSFERS: usize = 4;

/// Notes and other text files, which travel before images and attachments.
fn is_text_path(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    matches!(extension.as_str(), "md" | "markdown" | "txt" | "json" | "yaml" | "yml" | "mmd" | "csv" | "canvas" | "excalidraw")
}

/// Whether `action` takes a change of this device to the host.
fn is_outgoing(action: SyncAction) -> bool {
    matches!(action, SyncAction::Upload | SyncAction::DeleteRemote)
}

/// One run over the files of a sync, recording what travelled.
struct Pass<'a> {
    app: &'a AppHandle,
    state: &'a MirrorState,
    store: &'a CopyStore,
    library_id: &'a str,
    host_root: &'a str,
    local: &'a BTreeMap<String, FileStamp>,
    remote: &'a BTreeMap<String, FileStamp>,
    /// Files changed on both sides since the last sync.
    conflicted: &'a BTreeSet<String>,
    record: &'a mut CopyRecord,
    record_file: &'a Path,
    status: CopyStatus,
    /// Files written in the copy whose folder did not say how it keeps
    /// them: their stamps are read by listing the folder afterwards.
    downloaded: Vec<String>,
    /// Why the sync stopped (the host stopped answering).
    failure: Option<BackendError>,
    done: usize,
    total: usize,
    saved_at: std::time::Instant,
}

impl Pass<'_> {
    async fn run(&mut self, plans: &[(String, SyncAction)]) {
        use futures::StreamExt;
        if self.failure.is_some() {
            return;
        }
        let (app, store, library_id, host_root, local, remote, conflicted) =
            (self.app, self.store, self.library_id, self.host_root, self.local, self.remote, self.conflicted);
        // Up to `PARALLEL_TRANSFERS` files at once; their results come back
        // in order, and a lost host stops the rest (dropping the queue
        // cancels what was in flight; the next sync tries it again).
        let mut queue = futures::stream::FuturesOrdered::new();
        let mut pending = plans.iter();
        loop {
            while queue.len() < PARALLEL_TRANSFERS {
                let Some((path, action)) = pending.next() else { break };
                let both = conflicted.contains(path);
                queue.push_back(transfer(app, store, library_id, host_root, path, *action, local.get(path), remote.get(path), both));
            }
            let Some((path, applied, counted)) = queue.next().await else { break };
            if self.failure.is_some() {
                return;
            }
            self.status.count(counted);
            match applied {
                Ok(Outcome::Written { base, stamped }) => {
                    if !stamped {
                        self.downloaded.push(path.clone());
                    }
                    self.record.files.insert(path.clone(), base);
                }
                Ok(Outcome::Base(next)) => {
                    self.record.files.insert(path.clone(), next);
                }
                Ok(Outcome::Drop) => {
                    self.record.files.remove(path);
                }
                Ok(Outcome::Unchanged) => {}
                // Without the host the sync stops; a file that cannot travel
                // is skipped, and the next sync tries it again.
                Err(error) if connection_lost(&error) => self.failure = Some(error),
                Err(error) => {
                    log::error!("[notia:copy] a file of the copy did not sync: {}", error.message);
                    self.status.skipped.push(path.clone());
                }
            }
            self.done += 1;
            if self.saved_at.elapsed() >= SAVE_EVERY {
                self.save();
            }
        }
    }

    /// Saves what travelled so far and shows how far the sync went.
    fn save(&mut self) {
        if let Err(error) = write_json(self.record_file, &*self.record) {
            log::error!("[notia:copy] the progress of the copy was not saved: {}", error.message);
        }
        if let Ok(mut progress) = self.state.progress.lock() {
            *progress = Some((self.done, self.total));
        }
        crate::client_status::refresh(self.app);
        self.saved_at = std::time::Instant::now();
    }
}

/// What one action leaves in the record of the file.
enum Outcome {
    Base(SyncBase),
    /// A file written in the copy; `stamped` when the folder said how it
    /// keeps it (otherwise it is read by listing the folder afterwards).
    Written { base: SyncBase, stamped: bool },
    Drop,
    /// Nothing changed, or the file did not travel: the next sync tries again.
    Unchanged,
}

/// Keeps an Android process running while a long sync moves files, even
/// with the window hidden (a foreground service of type `dataSync`).
struct KeepRunning<'a> {
    app: &'a AppHandle,
    started: bool,
}

impl<'a> KeepRunning<'a> {
    fn begin(app: &'a AppHandle) -> Self {
        let started = app
            .try_state::<crate::mobile_continuity::ContinuityState>()
            .is_some_and(|state| crate::mobile_continuity::begin_android_work(state.inner(), Some("dataSync")));
        Self { app, started }
    }
}

impl Drop for KeepRunning<'_> {
    fn drop(&mut self) {
        if !self.started {
            return;
        }
        if let Some(state) = self.app.try_state::<crate::mobile_continuity::ContinuityState>() {
            crate::mobile_continuity::end_android_work(state.inner());
        }
    }
}

/// Uploads a file of the copy: as it is (`PUT /api/sync/upload`), or as a
/// command with base64 to an older host (up to 24 MB). `None`: too large
/// for that older host.
async fn upload(app: &AppHandle, library_id: &str, path: &str, modified_ms: i64, bytes: Vec<u8>) -> Result<Option<SyncFile>, BackendError> {
    let bytes = bytes::Bytes::from(bytes);
    if let Some(written) = crate::host_client::upload_file::<SyncFile>(app, library_id, path, modified_ms, bytes.clone()).await? {
        return Ok(Some(written));
    }
    if bytes.len() as u64 > MAX_SYNC_UPLOAD_BYTES {
        return Ok(None);
    }
    let payload = json!({ "payload": {
        "libraryId": library_id,
        "path": path,
        "contentBase64": base64::engine::general_purpose::STANDARD.encode(&bytes),
        "modifiedMs": modified_ms,
    }});
    crate::host_client::call_host(app, "host_sync_write", payload).await.map(Some)
}

/// One file of a pass, with what it counted.
#[allow(clippy::too_many_arguments)]
async fn transfer<'a>(
    app: &'a AppHandle,
    store: &'a CopyStore,
    library_id: &'a str,
    host_root: &'a str,
    path: &'a String,
    action: SyncAction,
    local: Option<&'a FileStamp>,
    remote: Option<&'a FileStamp>,
    both_sides: bool,
) -> (&'a String, Result<Outcome, BackendError>, CopyStatus) {
    let mut counted = CopyStatus::default();
    let applied = match (both_sides, local, remote) {
        (true, Some(local), Some(remote)) if matches!(action, SyncAction::Upload | SyncAction::Download) => {
            reconcile(app, store, library_id, host_root, path, action, local, remote, &mut counted).await
        }
        _ => apply(app, store, library_id, host_root, path, action, local, remote, &mut counted).await,
    };
    (path, applied, counted)
}

#[allow(clippy::too_many_arguments)]
async fn apply(
    app: &AppHandle,
    store: &CopyStore,
    library_id: &str,
    host_root: &str,
    path: &str,
    action: SyncAction,
    local: Option<&FileStamp>,
    remote: Option<&FileStamp>,
    status: &mut CopyStatus,
) -> Result<Outcome, BackendError> {
    let base = |remote: FileStamp, local: FileStamp| Outcome::Base(SyncBase { remote, local });
    match (action, local, remote) {
        (SyncAction::Adopt, Some(local), Some(remote)) => Ok(base(*remote, *local)),
        (SyncAction::Download, _, Some(remote)) => {
            let Some((_, bytes)) = crate::host_client::fetch_file(app, &format!("{host_root}/{path}")).await else {
                status.skipped.push(path.to_string());
                return Ok(Outcome::Unchanged);
            };
            let written = store.write(app, path, &bytes, remote.modified_ms)?;
            keep_base(app, library_id, path, &bytes);
            status.downloaded += 1;
            Ok(Outcome::Written {
                base: SyncBase { remote: *remote, local: written.unwrap_or(*remote) },
                stamped: written.is_some(),
            })
        }
        (SyncAction::Upload, Some(local), _) => {
            if local.size > crate::host_sync::MAX_SYNC_STREAM_BYTES {
                status.skipped.push(path.to_string());
                return Ok(Outcome::Unchanged);
            }
            let bytes = store.read(app, path)?;
            keep_base(app, library_id, path, &bytes);
            let written = upload(app, library_id, path, local.modified_ms, bytes).await?;
            let Some(written) = written else {
                status.skipped.push(path.to_string());
                return Ok(Outcome::Unchanged);
            };
            status.uploaded += 1;
            Ok(base(written.stamp, *local))
        }
        (SyncAction::DeleteLocal, _, _) => {
            store.delete(app, path)?;
            forget_base(app, library_id, path);
            status.deleted += 1;
            Ok(Outcome::Drop)
        }
        (SyncAction::DeleteRemote, _, _) => {
            let payload = json!({ "payload": { "libraryId": library_id, "path": path } });
            crate::host_client::call_host::<serde_json::Value>(app, "host_sync_delete", payload).await?;
            forget_base(app, library_id, path);
            status.deleted += 1;
            Ok(Outcome::Drop)
        }
        (SyncAction::Forget, _, _) => Ok(Outcome::Drop),
        _ => Ok(Outcome::Unchanged),
    }
}

// ---------- Files changed on both sides ----------

/// Largest text merged line by line; a larger one gets a conflict copy.
const MAX_MERGED_BYTES: usize = 1024 * 1024;
/// Conflicts of files kept per library for Settings.
const KEPT_FILE_CONFLICTS: usize = 200;

fn base_folder(app: &AppHandle, library_id: &str) -> Result<PathBuf, BackendError> {
    Ok(directory(app)?.join(format!("{}.base", folder_name(library_id, "biblioteca"))))
}

/// Where the content both sides had after the last sync of `path` is kept:
/// named by a digest of the path, never the path itself.
fn base_file(app: &AppHandle, library_id: &str, path: &str) -> Result<PathBuf, BackendError> {
    use sha2::{Digest, Sha256};
    let name: String = Sha256::digest(path.as_bytes()).iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    Ok(base_folder(app, library_id)?.join(name))
}

/// Keeps the content of a text file as both sides have it now: the base of
/// a later three-way merge.
fn keep_base(app: &AppHandle, library_id: &str, path: &str, bytes: &[u8]) {
    let Ok(file) = base_file(app, library_id, path) else { return };
    if !is_text_path(path) || bytes.len() > MAX_MERGED_BYTES || std::str::from_utf8(bytes).is_err() {
        let _ = std::fs::remove_file(file);
        return;
    }
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(file, bytes);
}

fn forget_base(app: &AppHandle, library_id: &str, path: &str) {
    if let Ok(file) = base_file(app, library_id, path) {
        let _ = std::fs::remove_file(file);
    }
}

fn read_base(app: &AppHandle, library_id: &str, path: &str) -> Option<String> {
    std::fs::read_to_string(base_file(app, library_id, path).ok()?).ok()
}

/// A file a sync could not reconcile by itself, for Settings.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileConflict {
    pub(crate) id: String,
    pub(crate) path: String,
    /// The version that lost, kept next to the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) copy_path: Option<String>,
    /// Merged: both versions are in the file, one after the other where they
    /// changed the same lines.
    pub(crate) merged: bool,
    pub(crate) at_ms: i64,
}

fn conflicts_file(app: &AppHandle, library_id: &str) -> Result<PathBuf, BackendError> {
    Ok(directory(app)?.join(format!("{}.conflicts.json", folder_name(library_id, "biblioteca"))))
}

/// The conflicts of files of the copy of `library_id`, newest first.
pub(crate) fn file_conflicts(app: &AppHandle, library_id: &str) -> Vec<FileConflict> {
    conflicts_file(app, library_id).map(|file| read_json::<Vec<FileConflict>>(&file)).unwrap_or_default()
}

fn note_file_conflict(app: &AppHandle, library_id: &str, path: &str, copy_path: Option<String>, merged: bool) {
    static WRITING: Mutex<()> = Mutex::new(());
    let _guard = WRITING.lock().unwrap_or_else(|error| error.into_inner());
    let Ok(file) = conflicts_file(app, library_id) else { return };
    let mut kept: Vec<FileConflict> = read_json(&file);
    kept.insert(0, FileConflict { id: uuid::Uuid::new_v4().to_string(), path: path.to_string(), copy_path, merged, at_ms: now_ms() });
    kept.truncate(KEPT_FILE_CONFLICTS);
    if let Err(error) = write_json(&file, &kept) {
        log::error!("[notia:copy] a conflict was not recorded: {}", error.message);
    }
}

/// Forgets a conflict of files the person already looked at.
pub(crate) fn dismiss_file_conflict(app: &AppHandle, library_id: &str, id: &str) -> Result<(), BackendError> {
    let file = conflicts_file(app, library_id)?;
    let mut kept: Vec<FileConflict> = read_json(&file);
    kept.retain(|conflict| conflict.id != id);
    write_json(&file, &kept)
}

/// `nota (conflicto del host 2026-11-13 1530).md`, next to `path`.
fn conflict_copy_path(path: &str, whose: &str) -> String {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H%M%S");
    let (folder, name) = path.rsplit_once('/').map_or(("", path), |(folder, name)| (folder, name));
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    let copy = format!("{stem} (conflicto {whose} {stamp}){extension}");
    if folder.is_empty() { copy } else { format!("{folder}/{copy}") }
}

/// A file both sides changed since the last sync. A text with its base is
/// merged by lines (`text_merge`): both edits stay, and where they touched
/// the same lines both versions stay one after the other; the result goes
/// to both sides. Anything else keeps the newest, as before, and the
/// version that lost stays next to it as a conflict copy, which the next
/// sync takes to the other side too. Nothing anybody wrote is lost.
#[allow(clippy::too_many_arguments)]
async fn reconcile(
    app: &AppHandle,
    store: &CopyStore,
    library_id: &str,
    host_root: &str,
    path: &str,
    action: SyncAction,
    local: &FileStamp,
    remote: &FileStamp,
    status: &mut CopyStatus,
) -> Result<Outcome, BackendError> {
    let Some((_, theirs)) = crate::host_client::fetch_file(app, &format!("{host_root}/{path}")).await else {
        status.skipped.push(path.to_string());
        return Ok(Outcome::Unchanged);
    };
    let mine = store.read(app, path)?;
    let texts = (std::str::from_utf8(&mine).ok(), std::str::from_utf8(&theirs).ok(), read_base(app, library_id, path));
    if let (Some(mine_text), Some(theirs_text), Some(base)) = texts {
        if is_text_path(path) && mine.len() <= MAX_MERGED_BYTES && theirs.len() <= MAX_MERGED_BYTES {
            let merged = notia_backend_core::text_merge::merge_texts(&base, mine_text, theirs_text);
            let bytes = merged.content.into_bytes();
            let now = now_ms();
            let written_local = store.write(app, path, &bytes, now)?;
            let payload = json!({ "payload": {
                "libraryId": library_id,
                "path": path,
                "contentBase64": base64::engine::general_purpose::STANDARD.encode(&bytes),
                "modifiedMs": now,
            }});
            let written: SyncFile = crate::host_client::call_host(app, "host_sync_write", payload).await?;
            keep_base(app, library_id, path, &bytes);
            status.downloaded += 1;
            status.uploaded += 1;
            if merged.conflicts > 0 {
                status.conflicts += 1;
                note_file_conflict(app, library_id, path, None, true);
            }
            log::info!("[notia:copy] a file changed on both sides was merged ({} overlapping changes)", merged.conflicts);
            return Ok(Outcome::Written {
                base: SyncBase { remote: written.stamp, local: written_local.unwrap_or(written.stamp) },
                stamped: written_local.is_some(),
            });
        }
    }
    // The version that loses stays next to the file, on this device first.
    let (lost, whose) = if action == SyncAction::Upload { (theirs, "del host") } else { (mine, "de esta copia") };
    let copy_path = conflict_copy_path(path, whose);
    store.write(app, &copy_path, &lost, now_ms())?;
    status.conflicts += 1;
    note_file_conflict(app, library_id, path, Some(copy_path), false);
    apply(app, store, library_id, host_root, path, action, Some(local), Some(remote), status).await
}

// ---------- The database ----------

fn copy_database_error() -> BackendError {
    storage("No se pudo leer o escribir la base de datos de la copia.")
}

/// Brings the copy's database in line with the host's (`sync_outbox`):
/// what this device changed goes first, then what the host changed after the
/// last change the copy took. A copy without the database, following
/// another one or recorded with an older exchange builds it again from the
/// host's rows, after sending its own changes.
async fn sync_database(
    app: &AppHandle,
    store: &CopyStore,
    library_id: &str,
    record: &mut CopyRecord,
    status: &mut CopyStatus,
) -> Result<(), BackendError> {
    if record.database_ms.is_some() && record.database_id.is_some() {
        match store.open_database(app) {
            Ok(connection) => {
                let connection = Mutex::new(connection);
                push_outbox(app, &connection, library_id, status).await?;
                if record.database_protocol == DATABASE_PROTOCOL {
                    if let Some(cursor) = pull_feed(app, &connection, library_id, record, status).await? {
                        record.feed_cursor = cursor;
                        return Ok(());
                    }
                }
                let Some(rows) = host_rows(app, library_id).await? else {
                    return Ok(());
                };
                let connection = connection.into_inner().map_err(|_| copy_database_error())?;
                return replace_rows(&connection, rows, record, status, true);
            }
            // A database that never arrived is built; any other failure
            // keeps the copy as it is.
            Err(message) if message == crate::database::COPY_WITHOUT_DATABASE => {}
            Err(message) => {
                log::error!("[notia:copy] the database of the copy did not open: {message}");
                return Err(copy_database_error());
            }
        }
    }
    build_database(app, store, library_id, record, status).await
}

/// Runs `work` on the copy's database; the lock is never held while waiting
/// for the host.
fn with_rows<T>(connection: &Mutex<rusqlite::Connection>, work: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>) -> Result<T, BackendError> {
    let connection = connection.lock().map_err(|_| copy_database_error())?;
    work(&connection).map_err(|_| copy_database_error())
}

/// Sends the outbox of this device in batches and purges each one the host
/// confirms.
async fn push_outbox(app: &AppHandle, connection: &Mutex<rusqlite::Connection>, library_id: &str, status: &mut CopyStatus) -> Result<(), BackendError> {
    let client_id = with_rows(connection, crate::sync_outbox::client_id)?;
    loop {
        let mut pending = with_rows(connection, |connection| crate::sync_outbox::pending(connection, MAX_ROW_CHANGES))?;
        if pending.is_empty() {
            return Ok(());
        }
        // Times travel on the host's clock (`host_client::clock_offset_ms`).
        let offset = crate::host_client::clock_offset_ms();
        for entry in &mut pending {
            entry.created_at = entry.created_at.saturating_add(offset);
        }
        let payload = json!({ "payload": { "libraryId": library_id, "clientId": client_id, "changes": &pending } });
        let reply: DatabasePushReply = crate::host_client::call_host(app, "host_sync_database_push", payload).await?;
        let sent = pending.last().map_or(0, |entry| entry.id);
        // Only what this batch held leaves the outbox.
        with_rows(connection, |connection| crate::sync_outbox::acknowledge(connection, reply.acknowledged.min(sent)))?;
        status.rows_uploaded += reply.report.applied;
        if reply.acknowledged < sent {
            return Err(storage("El host no confirmó los cambios de la base de datos."));
        }
    }
}

/// Takes the host's feed after the copy's cursor. Returns the new cursor, or
/// `None` when the copy must build its database again (the host's database
/// is another one).
async fn pull_feed(
    app: &AppHandle,
    connection: &Mutex<rusqlite::Connection>,
    library_id: &str,
    record: &CopyRecord,
    status: &mut CopyStatus,
) -> Result<Option<i64>, BackendError> {
    let client_id = with_rows(connection, crate::sync_outbox::client_id)?;
    let mut since = record.feed_cursor;
    loop {
        let payload = json!({ "payload": { "libraryId": library_id, "since": since, "databaseId": record.database_id, "clientId": client_id } });
        let reply: DatabaseChanges = crate::host_client::call_host(app, "host_sync_database_changes", payload).await?;
        if reply.reset {
            return Ok(None);
        }
        if !reply.batch.changes.is_empty() {
            // The host's times, read on this device's clock.
            let offset = crate::host_client::clock_offset_ms();
            let mut changes = reply.batch.changes;
            for change in &mut changes {
                change.created_at = change.created_at.saturating_sub(offset);
            }
            let report = with_rows(connection, |connection| crate::sync_outbox::apply_remote(connection, &changes, false))?;
            status.rows_downloaded += report.applied;
            status.conflicts += report.conflicts;
            note_tables(status, &report.tables);
        }
        since = reply.batch.last_id;
        if !reply.batch.more {
            return Ok(Some(since));
        }
    }
}

/// Every row of the host's tables, with the feed cursor of the first page
/// and the id of the host's database.
struct HostRows {
    rows: Vec<crate::sync_outbox::OutboxEntry>,
    feed_cursor: i64,
    database_id: Option<String>,
}

/// The host's rows, page by page. `None` when the host has no database.
async fn host_rows(app: &AppHandle, library_id: &str) -> Result<Option<HostRows>, BackendError> {
    let mut rows = Vec::new();
    let mut after: Option<crate::sync_outbox::SnapshotCursor> = None;
    let mut first: Option<(i64, Option<String>)> = None;
    loop {
        let payload = json!({ "payload": { "libraryId": library_id, "after": after } });
        let page: Option<DatabaseSnapshot> = crate::host_client::call_host(app, "host_sync_database_snapshot", payload).await?;
        let Some(page) = page else {
            return Ok(None);
        };
        first.get_or_insert((page.feed_cursor, page.database_id.clone()));
        rows.extend(page.page.changes);
        match page.page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    let (feed_cursor, database_id) = first.unwrap_or_default();
    Ok(Some(HostRows { rows, feed_cursor, database_id }))
}

/// Replaces the rows of the copy's database with the host's, in short
/// batches (`sync_outbox::replace_all_in_batches`): the window keeps
/// reading and writing it meanwhile.
fn replace_rows(connection: &rusqlite::Connection, host: HostRows, record: &mut CopyRecord, status: &mut CopyStatus, in_use: bool) -> Result<(), BackendError> {
    // A database the window works on: short batches, never empty. One built
    // aside (the first copy): a single transaction.
    let report = if in_use {
        crate::sync_outbox::replace_all_in_batches(connection, &host.rows, MAX_ROW_CHANGES)
    } else {
        crate::sync_outbox::replace_all(connection, &host.rows)
    }
    .map_err(|_| copy_database_error())?;
    status.rows_downloaded += report.applied;
    note_tables(status, &report.tables);
    record.database_ms = Some(now_ms());
    record.database_id = host.database_id;
    record.feed_cursor = host.feed_cursor;
    record.database_protocol = DATABASE_PROTOCOL;
    Ok(())
}

/// Builds the database of a copy that has none: a new database with the
/// host's rows, made aside and moved into place once complete, so the copy
/// never opens half built.
async fn build_database(app: &AppHandle, store: &CopyStore, library_id: &str, record: &mut CopyRecord, status: &mut CopyStatus) -> Result<(), BackendError> {
    let Some(host) = host_rows(app, library_id).await? else {
        return Ok(());
    };
    let target = store.database_path(app)?;
    let staging = target.with_file_name("notia.db.building");
    remove_database_files(&staging);
    // No database at the target: a journal left there belongs to none.
    if !target.exists() {
        remove_database_files(&target);
    }
    let mut next = CopyRecord::default();
    let built = (|| {
        let connection = rusqlite::Connection::open(&staging).map_err(|_| copy_database_error())?;
        crate::database::migrate(&connection).map_err(|_| copy_database_error())?;
        replace_rows(&connection, host, &mut next, status, false)?;
        // Closing the only connection folds the WAL into the file.
        connection.close().map_err(|_| copy_database_error())?;
        crate::database::release_connections(&target);
        std::fs::rename(&staging, &target).map_err(|_| storage("No se pudo guardar la base de datos de la copia."))?;
        crate::database::forget_migrated(&target);
        Ok(())
    })();
    if let Err(error) = built {
        remove_database_files(&staging);
        return Err(error);
    }
    record.database_ms = next.database_ms;
    record.database_id = next.database_id;
    record.feed_cursor = next.feed_cursor;
    record.database_protocol = next.database_protocol;
    Ok(())
}

/// Deletes a database file that no connection uses, with its journals.
fn remove_database_files(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suffix in ["-wal", "-shm"] {
        let mut journal = path.as_os_str().to_owned();
        journal.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(journal));
    }
}

// ---------- The SAF folder of the copy (Android) ----------

#[cfg(target_os = "android")]
mod saf {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use crate::backend::mirror_sync::{is_synced_path, FileStamp};
    use crate::backend::{BackendError, BackendErrorCode, LogicalPathDto};
    use crate::host::{AppHandle, Manager};
    use crate::mobile_directory_picker::{self as picker, AndroidDirectoryPickerState};

    fn failed(message: impl Into<String>) -> BackendError {
        BackendError::new(BackendErrorCode::Storage, message, true)
    }

    /// A failure of the SAF folder: a revoked permission becomes
    /// [`super::COPY_FOLDER_LOST`] (the sync stops and the person is asked
    /// to choose the folder again); anything else, `fallback`.
    fn saf_error(message: &str, fallback: &str) -> BackendError {
        if super::permission_lost(message) {
            BackendError::new(BackendErrorCode::Forbidden, super::COPY_FOLDER_LOST, false)
        } else {
            failed(fallback)
        }
    }

    /// Why the provider refused to create a file of the copy, without its
    /// name or URIs: depth, name length, extension and the provider's reason.
    fn log_create_failure(segments: &[String], message: &str) {
        let name = segments.last().map(String::as_str).unwrap_or_default();
        let extension = name.rsplit_once('.').map(|(_, extension)| extension).filter(|extension| extension.len() <= 8).unwrap_or("");
        let reason = crate::notia_timer::redact_saf_uris(message)
            .split(' ')
            .map(|token| if token.contains('/') { "[path-redacted]" } else { token })
            .collect::<Vec<_>>()
            .join(" ");
        log::warn!(
            "[notia:copy] SAF create failed depth={} name_chars={} extension={extension:?} reason={reason:?}",
            segments.len(),
            name.chars().count(),
        );
    }

    fn picker_state(app: &AppHandle) -> &'static AndroidDirectoryPickerState {
        app.state::<AndroidDirectoryPickerState>().inner()
    }

    fn segments(path: &str) -> Result<Vec<String>, BackendError> {
        let logical = LogicalPathDto::new(path)?;
        Ok(logical.as_str().split('/').map(str::to_owned).collect())
    }

    /// The document URI of a file of the copy, when it exists.
    fn document(app: &AppHandle, tree_uri: &str, path: &str) -> Result<Option<String>, BackendError> {
        LogicalPathDto::new(path)?;
        let lookup = format!("{}/{path}", tree_uri.trim_end_matches('/'));
        Ok(crate::filesystem::android_saf::resolve_document_uri(picker_state(app), &lookup, Some(tree_uri)))
    }

    pub(super) fn list(app: &AppHandle, tree_uri: &str) -> Result<BTreeMap<String, FileStamp>, BackendError> {
        let entries = picker::read_android_flat_entries(picker_state(app), tree_uri)
            .map_err(|message| saf_error(&message, "No se pudo leer la carpeta de la copia; volvé a elegirla en Configuraciones → General."))?;
        let prefix = format!("{}/", tree_uri.trim_end_matches('/'));
        Ok(entries
            .into_iter()
            .filter(|entry| entry.node_type == "file")
            .filter_map(|entry| {
                let path = entry.path.strip_prefix(&prefix)?.to_string();
                (is_synced_path(&path) && LogicalPathDto::new(&path).is_ok()).then(|| {
                    let stamp = FileStamp { size: entry.size.unwrap_or_default(), modified_ms: entry.last_modified.unwrap_or_default() };
                    (path, stamp)
                })
            })
            .collect())
    }

    pub(super) fn read(app: &AppHandle, tree_uri: &str, path: &str) -> Result<Option<Vec<u8>>, BackendError> {
        let Some(uri) = document(app, tree_uri, path)? else {
            return Ok(None);
        };
        picker::read_android_content_bytes(picker_state(app), &uri)
            .map(|(_, bytes)| Some(bytes))
            .map_err(|message| saf_error(&message, "No se pudo leer un archivo de la copia."))
    }

    /// Creates the file (and its folders) when missing and writes it.
    /// Returns the file as the folder keeps it, when the provider says.
    pub(super) fn write(
        app: &AppHandle,
        tree_uri: &str,
        folders: &Mutex<BTreeMap<String, String>>,
        path: &str,
        bytes: &[u8],
    ) -> Result<Option<FileStamp>, BackendError> {
        let state = picker_state(app);
        let segments = segments(path)?;
        let create_failed = |message: String| {
            log_create_failure(&segments, &message);
            saf_error(&message, "No se pudo crear un archivo en la copia.")
        };
        let uri = match segments.split_last() {
            Some((name, parents)) if !parents.is_empty() => {
                let folder = parents.join("/");
                let known = folders.lock().ok().and_then(|folders| folders.get(&folder).cloned());
                let parent = match known {
                    Some(uri) => uri,
                    None => {
                        let uri = picker::create_android_path_entry(state, tree_uri, parents, "folder", None).map_err(create_failed)?;
                        if let Ok(mut folders) = folders.lock() {
                            folders.insert(folder, uri.clone());
                        }
                        uri
                    }
                };
                picker::create_android_tree_entry(state, &parent, name, "file", None).map_err(create_failed)?
            }
            _ => picker::create_android_path_entry(state, tree_uri, &segments, "file", None).map_err(create_failed)?,
        };
        let stamp = picker::write_android_content_bytes_stamped(state, &uri, bytes)
            .map_err(|_| failed("No se pudo guardar un archivo en la copia."))?;
        picker::put_android_path_lru(state, format!("{}/{path}", tree_uri.trim_end_matches('/')), uri);
        Ok(stamp.map(|(size, modified_ms)| FileStamp { size, modified_ms }))
    }

    pub(super) fn delete(app: &AppHandle, tree_uri: &str, path: &str) -> Result<(), BackendError> {
        let Some(uri) = document(app, tree_uri, path)? else {
            return Ok(());
        };
        picker::delete_android_tree_entry(picker_state(app), &uri).map_err(|_| failed("No se pudo borrar un archivo de la copia."))?;
        picker::invalidate_android_path_lru(picker_state(app), &format!("{}/{path}", tree_uri.trim_end_matches('/')));
        Ok(())
    }

    pub(super) fn open_database(app: &AppHandle, tree_uri: &str) -> Result<rusqlite::Connection, String> {
        crate::database::open_mobile_copy_database(app, tree_uri)
    }

    pub(super) fn database_path(app: &AppHandle, tree_uri: &str) -> Result<std::path::PathBuf, BackendError> {
        crate::database::mobile_database_path(app, tree_uri).map_err(failed)
    }

    pub(super) fn changed(app: &AppHandle, tree_uri: &str) {
        picker::invalidate_tree_cache(picker_state(app), tree_uri);
        picker::mark_tree_mutated(picker_state(app), tree_uri);
    }

    pub(super) fn local_writes() -> u64 {
        picker::library_writes()
    }

    /// The person picks the folder of the copy. It must be empty, or an
    /// earlier copy: other files would travel to the host as new ones.
    pub(super) fn pick_folder(app: &AppHandle) -> Result<crate::backend::connection::CopyFolder, BackendError> {
        let picked = picker::pick_android_directory_tree(app.state(), app.state(), None).map_err(failed)?;
        let uri = picked.uri.ok_or_else(|| failed("El selector no devolvió una carpeta."))?;
        let entries = picker::read_android_flat_entries(picker_state(app), &uri)
            .map_err(|_| failed("No se pudo leer la carpeta elegida."))?;
        let prefix = format!("{}/", uri.trim_end_matches('/'));
        let marked = entries.iter().any(|entry| entry.path.strip_prefix(&prefix) == Some(super::MARK_PATH));
        let has_files = entries.iter().any(|entry| {
            let path = entry.path.strip_prefix(&prefix).unwrap_or(&entry.path);
            path != ".notia" && !path.starts_with(".notia/")
        });
        if has_files && !marked {
            return Err(BackendError::invalid_input(
                "Elegí una carpeta vacía para la copia: lo que tenga se subiría al host como archivos nuevos.",
            ));
        }
        let name = crate::backend::library_tree::library_display_name(&uri);
        Ok(crate::backend::connection::CopyFolder { uri, name })
    }
}

#[cfg(not(target_os = "android"))]
mod saf {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use crate::backend::mirror_sync::FileStamp;
    use crate::backend::BackendError;
    use crate::host::AppHandle;

    fn unavailable() -> BackendError {
        super::unavailable("La carpeta SAF de la copia solo existe en Android.")
    }

    pub(super) fn list(_app: &AppHandle, _tree_uri: &str) -> Result<BTreeMap<String, FileStamp>, BackendError> {
        Err(unavailable())
    }

    pub(super) fn read(_app: &AppHandle, _tree_uri: &str, _path: &str) -> Result<Option<Vec<u8>>, BackendError> {
        Err(unavailable())
    }

    pub(super) fn write(
        _app: &AppHandle,
        _tree_uri: &str,
        _folders: &Mutex<BTreeMap<String, String>>,
        _path: &str,
        _bytes: &[u8],
    ) -> Result<Option<FileStamp>, BackendError> {
        Err(unavailable())
    }

    pub(super) fn delete(_app: &AppHandle, _tree_uri: &str, _path: &str) -> Result<(), BackendError> {
        Err(unavailable())
    }

    pub(super) fn open_database(_app: &AppHandle, _tree_uri: &str) -> Result<rusqlite::Connection, String> {
        Err(unavailable().message)
    }

    pub(super) fn database_path(_app: &AppHandle, _tree_uri: &str) -> Result<std::path::PathBuf, BackendError> {
        Err(unavailable())
    }

    pub(super) fn changed(_app: &AppHandle, _tree_uri: &str) {}

    /// Windows, Linux and macOS list the copy on every sync.
    pub(super) fn local_writes() -> u64 {
        0
    }
}

/// Android: the person picks the folder of the copy (Configuraciones →
/// General). Windows and Linux keep it in the app data folder.
pub(crate) async fn pick_copy_folder(app: AppHandle) -> Result<(), BackendError> {
    #[cfg(target_os = "android")]
    {
        let picker_app = app.clone();
        let folder = crate::host::async_runtime::spawn_blocking(move || saf::pick_folder(&picker_app))
            .await
            .map_err(|_| storage("No se pudo abrir el selector de carpetas."))??;
        let mut settings = crate::connection::settings(&app);
        settings.copy_folder = Some(folder);
        crate::connection::store(&app, &settings)?;
        // The new folder is listed on the next sync.
        if let Some(state) = state(&app) {
            if let Ok(mut listed) = state.listed_at.lock() {
                *listed = None;
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err(unavailable("En este equipo la copia se guarda sola en la carpeta de datos de Notia."))
    }
}

// ---------- The copy as the library of this device ----------

/// Opens the copy as the library of this device: the window works on it,
/// and it syncs with the host in the background. Returns its id.
pub(crate) fn open_copy(app: &AppHandle) -> Result<String, BackendError> {
    if !keeps_copy(app) {
        return Err(unavailable("Este equipo no guarda una copia de la biblioteca del host."));
    }
    let never_synced = || {
        BackendError::new(
            BackendErrorCode::NotFound,
            "Todavía no hay una copia de la biblioteca en este equipo: conectate al host al menos una vez.",
            true,
        )
    };
    let current: CurrentCopy = read_json(&directory(app)?.join(CURRENT_FILE));
    if current.library_id.is_empty() || current.host_address != crate::connection::settings(app).host_address {
        return Err(never_synced());
    }
    let record_file = record_path(app, &current.library_id)?;
    let mut record: CopyRecord = read_json(&record_file);
    if record.database_ms.is_none() {
        return Err(BackendError::new(
            BackendErrorCode::NotFound,
            "La copia de este equipo todavía no tiene la base de datos de la biblioteca: conectate al host para completarla.",
            true,
        ));
    }
    let (library, location) = open_copy_library(app, &record).ok_or_else(never_synced)??;
    let previous = crate::library_catalog::select_library(app, Some(&library.id))?;
    if previous.as_deref() != Some(library.id.as_str()) && record.local_library_id.as_deref() != previous.as_deref() {
        record.previous_selection = previous;
    }
    record.local_library_id = Some(library.id.clone());
    write_json(&record_file, &record)?;
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let CopyLocation::Folder(folder) = &location {
        // What this device writes in its copy reaches the host in seconds.
        let watcher_app = app.clone();
        crate::sync_signal::watch_folder(folder, move || is_syncing(&watcher_app));
    }
    if let Ok(mut copy) = OPEN_COPY.lock() {
        *copy = Some(location);
    }
    if let Some(state) = state(app) {
        state.open.store(true, Ordering::SeqCst);
    }
    crate::client_status::refresh(app);
    Ok(library.id)
}

/// The copy as a library of this device (added to the catalog), or `None`
/// when this device has not synced it yet.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn open_copy_library(
    app: &AppHandle,
    record: &CopyRecord,
) -> Option<Result<(crate::library_catalog::CatalogLibrary, CopyLocation), BackendError>> {
    let folder = record.folder.clone().filter(|folder| folder.is_dir())?;
    Some(crate::library_catalog::add_desktop_library(app, &folder).map(|library| {
        (library, CopyLocation::Folder(std::fs::canonicalize(&folder).unwrap_or(folder)))
    }))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn open_copy_library(
    app: &AppHandle,
    record: &CopyRecord,
) -> Option<Result<(crate::library_catalog::CatalogLibrary, CopyLocation), BackendError>> {
    let folder = crate::connection::settings(app).copy_folder?;
    if record.folder_uri.as_deref() != Some(folder.uri.as_str()) || record.database_ms.is_none() && record.files.is_empty() {
        return None;
    }
    Some(crate::library_catalog::add_android_library(app, &folder.uri).map(|library| (library, CopyLocation::Saf(folder.uri))))
}

/// This device goes back to Host mode: the window opens the library it
/// had before the copy. The copy stays for a later return to Client.
pub(crate) fn close_copy(app: &AppHandle) -> Result<(), BackendError> {
    crate::database::release_all_connections();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Some(Some(CopyLocation::Folder(folder))) = OPEN_COPY.lock().ok().as_deref() {
        crate::sync_signal::stop_watching(folder);
    }
    if let Some(state) = state(app) {
        state.open.store(false, Ordering::SeqCst);
        if let Ok(mut listed) = state.listed_at.lock() {
            *listed = None;
        }
    }
    if let Ok(mut copy) = OPEN_COPY.lock() {
        *copy = None;
    }
    let current: CurrentCopy = read_json(&directory(app)?.join(CURRENT_FILE));
    if current.library_id.is_empty() {
        return Ok(());
    }
    let record_file = record_path(app, &current.library_id)?;
    let mut record: CopyRecord = read_json(&record_file);
    if let Some(previous) = record.previous_selection.take() {
        let _ = crate::library_catalog::select_library(app, Some(&previous));
        write_json(&record_file, &record)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_safe() {
        assert_eq!(folder_name("Mi: Biblioteca/2026", "x"), "Mi Biblioteca2026");
        assert_eq!(folder_name("..", "Biblioteca"), "Biblioteca");
        assert_eq!(folder_name("  ", "Biblioteca"), "Biblioteca");
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn after_a_complete_pass_the_host_sends_only_what_changed() {
        use crate::backend::connection::{ConnectionSettings, RunMode};
        use crate::host::{AppPaths, HostPorts};

        let root = std::env::temp_dir().join(format!("notia-copy-journal-{}", uuid::Uuid::new_v4()));
        let (_host, port, stop, library_id) = crate::host_client::test_host::start(&root);
        let library = root.join("Biblioteca");
        std::fs::create_dir_all(library.join("Notas")).expect("notes");
        std::fs::write(library.join("Notas/a.md"), "uno").expect("a");
        std::fs::write(library.join("Notas/b.md"), "dos").expect("b");

        let client = crate::create_app(AppPaths::new(Some(root.join("client")), None), HostPorts::default());
        let settings = ConnectionSettings { mode: RunMode::Client, host_address: format!("127.0.0.1:{port}"), ..ConnectionSettings::default() };
        crate::connection::store(&client, &settings).expect("settings");
        crate::host::async_runtime::block_on(async {
            crate::host_client::auth_login(&client, &library_id, "owner", "contraseña-1", false, false).await.expect("login");
            sync(&client).await.expect("first sync");
        });
        let record_file = record_path(&client, &library_id).expect("record");
        let first: CopyRecord = read_json(&record_file);
        assert!(first.files_revision.is_some(), "a complete pass keeps the journal position");
        let full_at = first.full_manifest_ms;

        // The host adds a note and deletes a folder's note; its watcher sees it.
        let canonical = std::fs::canonicalize(&library).expect("canonical");
        let position = first.files_revision.clone().expect("position");
        std::fs::write(library.join("Notas/c.md"), "tres").expect("c");
        std::fs::remove_file(library.join("Notas/b.md")).expect("delete b");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while crate::sync_signal::changed_since(&canonical, &position.epoch, position.revision).is_none_or(|changed| changed.len() < 2) {
            assert!(std::time::Instant::now() < deadline, "the host's watcher did not see the changes");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let status = crate::host::async_runtime::block_on(sync(&client)).expect("second sync");
        assert_eq!((status.downloaded, status.deleted), (1, 1), "{status:?}");
        let copy = directory(&client).expect("directory").join(folder_name(&library_id, "x")).join("Biblioteca");
        assert_eq!(std::fs::read_to_string(copy.join("Notas/c.md")).expect("c"), "tres");
        assert!(!copy.join("Notas/b.md").exists());
        assert_eq!(std::fs::read_to_string(copy.join("Notas/a.md")).expect("a kept"), "uno");
        let second: CopyRecord = read_json(&record_file);
        assert_eq!(second.full_manifest_ms, full_at, "the second manifest was only the changes");

        // With the copy open, its folder is watched: after a complete pass,
        // only what changed in it is listed again.
        open_copy(&client).expect("open the copy");
        crate::host::async_runtime::block_on(sync(&client)).expect("pass with the folder watched");
        let watched: CopyRecord = read_json(&record_file);
        let listed_at = watched.full_listing_ms;
        let local_position = watched.local_revision.clone().expect("the copy's journal position");
        std::fs::write(copy.join("Notas/a.md"), "uno, editada en la copia").expect("edit on the copy");
        let copy_root = std::fs::canonicalize(&copy).expect("copy root");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while crate::sync_signal::changed_since(&copy_root, &local_position.epoch, local_position.revision).is_none_or(|changed| changed.is_empty()) {
            assert!(std::time::Instant::now() < deadline, "the copy's watcher did not see the edit");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let pushed = crate::host::async_runtime::block_on(sync(&client)).expect("edit goes up");
        assert_eq!(pushed.uploaded, 1, "{pushed:?}");
        assert_eq!(std::fs::read_to_string(library.join("Notas/a.md")).expect("host a"), "uno, editada en la copia");
        let third: CopyRecord = read_json(&record_file);
        assert_eq!(third.full_listing_ms, listed_at, "the copy was not listed whole");
        close_copy(&client).expect("close the copy");

        stop.stop();
        crate::sync_signal::stop_watching(&canonical);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn a_rename_on_either_side_keeps_the_edit_the_other_side_made() {
        use crate::backend::connection::{ConnectionSettings, RunMode};
        use crate::host::{AppPaths, HostPorts};

        let root = std::env::temp_dir().join(format!("notia-copy-move-{}", uuid::Uuid::new_v4()));
        let (_host, port, stop, library_id) = crate::host_client::test_host::start(&root);
        let library = root.join("Biblioteca");
        std::fs::create_dir_all(library.join("Notas")).expect("notes");
        let write = |path: &Path, text: &str, modified_ms: i64| {
            std::fs::write(path, text).expect("write");
            let file = std::fs::OpenOptions::new().write(true).open(path).expect("open");
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(modified_ms as u64)).expect("time");
        };
        let base_ms = 1_750_000_000_000_i64;
        write(&library.join("Notas/a.md"), "nota a", base_ms);
        write(&library.join("Notas/b.md"), "nota b", base_ms + 1);

        let client = crate::create_app(AppPaths::new(Some(root.join("client")), None), HostPorts::default());
        let settings = ConnectionSettings { mode: RunMode::Client, host_address: format!("127.0.0.1:{port}"), ..ConnectionSettings::default() };
        crate::connection::store(&client, &settings).expect("settings");
        crate::host::async_runtime::block_on(async {
            crate::host_client::auth_login(&client, &library_id, "owner", "contraseña-1", false, false).await.expect("login");
            sync(&client).await.expect("first sync");
        });
        let copy = directory(&client).expect("directory").join(folder_name(&library_id, "x")).join("Biblioteca");

        // The copy renames a.md while the host edits it; the host renames
        // b.md while the copy edits it.
        std::fs::rename(copy.join("Notas/a.md"), copy.join("Notas/a renombrada.md")).expect("rename on the copy");
        write(&library.join("Notas/a.md"), "nota a editada en el host", base_ms + 10_000);
        std::fs::rename(library.join("Notas/b.md"), library.join("Notas/b renombrada.md")).expect("rename on the host");
        write(&copy.join("Notas/b.md"), "nota b editada en la copia", base_ms + 10_000);

        let first = crate::host::async_runtime::block_on(sync(&client)).expect("moves");
        assert_eq!(first.moved, 2, "{first:?}");
        crate::host::async_runtime::block_on(sync(&client)).expect("the edits follow");
        for side in [&copy, &library] {
            assert!(!side.join("Notas/a.md").exists() && !side.join("Notas/b.md").exists(), "no old file comes back");
            assert_eq!(std::fs::read_to_string(side.join("Notas/a renombrada.md")).expect("a"), "nota a editada en el host");
            assert_eq!(std::fs::read_to_string(side.join("Notas/b renombrada.md")).expect("b"), "nota b editada en la copia");
        }

        // A file larger than a command can carry travels as it is.
        let large = vec![7_u8; 25 * 1024 * 1024 + 3];
        std::fs::write(copy.join("video.bin"), &large).expect("large file");
        let uploaded = crate::host::async_runtime::block_on(sync(&client)).expect("large upload");
        assert!(uploaded.skipped.is_empty(), "{uploaded:?}");
        assert_eq!(std::fs::metadata(library.join("video.bin")).expect("on the host").len(), large.len() as u64);

        stop.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn notes_configuration_and_agent_files_open_a_copy_first() {
        assert!(is_essential_path("Notas/idea.md"));
        assert!(is_essential_path(".notia/ink/Notas/idea.md.json"));
        assert!(is_essential_path(".agent/memory/perfil.md"));
        assert!(!is_essential_path("Adjuntos/foto.jpg"));
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn edits_on_both_sides_are_merged_and_a_binary_keeps_a_conflict_copy() {
        use crate::backend::connection::{ConnectionSettings, RunMode};
        use crate::host::{AppPaths, HostPorts};

        let root = std::env::temp_dir().join(format!("notia-copy-merge-{}", uuid::Uuid::new_v4()));
        let (_host, port, stop, library_id) = crate::host_client::test_host::start(&root);
        let library = root.join("Biblioteca");
        let write = |path: &Path, bytes: &[u8], modified_ms: i64| {
            std::fs::write(path, bytes).expect("write");
            let file = std::fs::OpenOptions::new().write(true).open(path).expect("open");
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(modified_ms as u64)).expect("time");
        };
        let base_ms = 1_750_000_000_000_i64;
        write(&library.join("nota.md"), b"titulo\nuno\ndos\ntres\n", base_ms);
        write(&library.join("foto.png"), b"PNG-original", base_ms);

        let client = crate::create_app(AppPaths::new(Some(root.join("client")), None), HostPorts::default());
        let settings = ConnectionSettings { mode: RunMode::Client, host_address: format!("127.0.0.1:{port}"), ..ConnectionSettings::default() };
        crate::connection::store(&client, &settings).expect("settings");
        crate::host::async_runtime::block_on(async {
            crate::host_client::auth_login(&client, &library_id, "owner", "contraseña-1", false, false).await.expect("login");
            sync(&client).await.expect("first sync");
        });
        let copy = directory(&client).expect("directory").join(folder_name(&library_id, "x")).join("Biblioteca");

        // Offline, both sides edit the note (other lines) and the photo.
        write(&copy.join("nota.md"), b"titulo\nuno en la copia\ndos\ntres\n", base_ms + 10_000);
        write(&library.join("nota.md"), b"titulo\nuno\ndos\ntres en el host\n", base_ms + 20_000);
        write(&copy.join("foto.png"), b"PNG-copia", base_ms + 10_000);
        write(&library.join("foto.png"), b"PNG-host", base_ms + 20_000);
        let status = crate::host::async_runtime::block_on(sync(&client)).expect("reconciling sync");
        assert!(status.conflicts >= 1, "{status:?}");

        let merged = "titulo\nuno en la copia\ndos\ntres en el host\n";
        assert_eq!(std::fs::read_to_string(copy.join("nota.md")).expect("copy note"), merged);
        assert_eq!(std::fs::read_to_string(library.join("nota.md")).expect("host note"), merged);
        // The host's photo is newer and wins; the copy's stays next to it.
        assert_eq!(std::fs::read(copy.join("foto.png")).expect("photo"), b"PNG-host");
        let kept = file_conflicts(&client, &library_id);
        let copy_path = kept.iter().find_map(|conflict| conflict.copy_path.clone()).expect("a conflict copy");
        assert!(copy_path.starts_with("foto (conflicto de esta copia "), "{copy_path}");
        assert_eq!(std::fs::read(copy.join(&copy_path)).expect("conflict copy"), b"PNG-copia");
        // The next sync takes the conflict copy to the host too.
        crate::host::async_runtime::block_on(sync(&client)).expect("next sync");
        assert_eq!(std::fs::read(library.join(&copy_path)).expect("host conflict copy"), b"PNG-copia");
        dismiss_file_conflict(&client, &library_id, &kept[0].id).expect("dismiss");
        assert_eq!(file_conflicts(&client, &library_id).len(), kept.len() - 1);

        stop.stop();
        let _ = std::fs::remove_dir_all(&root);
    }

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn the_copy_follows_the_host_and_keeps_the_last_modified_file() {
        use crate::backend::connection::{ConnectionSettings, RunMode};
        use crate::host::{AppPaths, HostPorts};

        let root = std::env::temp_dir().join(format!("notia-copy-{}", uuid::Uuid::new_v4()));
        let (host, port, stop, library_id) = crate::host_client::test_host::start(&root);
        let library = root.join("Biblioteca");
        std::fs::create_dir_all(library.join("Notas")).expect("notes");
        let write = |path: &Path, text: &str, modified_ms: i64| {
            std::fs::write(path, text).expect("write");
            let file = std::fs::OpenOptions::new().write(true).open(path).expect("open");
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(modified_ms as u64)).expect("time");
        };
        let base_ms = 1_750_000_000_000_i64;
        write(&library.join("Notas/a.md"), "uno", base_ms);
        write(&library.join("b.md"), "dos", base_ms);
        // The handwriting of a note is part of the library.
        std::fs::create_dir_all(library.join(".notia/ink/Notas")).expect("ink folder");
        write(&library.join(".notia/ink/Notas/a.md.json"), "{\"strokes\":[]}", base_ms);

        let client = crate::create_app(AppPaths::new(Some(root.join("client")), None), HostPorts::default());
        let settings = ConnectionSettings { mode: RunMode::Client, host_address: format!("127.0.0.1:{port}"), ..ConnectionSettings::default() };
        crate::connection::store(&client, &settings).expect("settings");

        crate::host::async_runtime::block_on(async {
            crate::host_client::auth_login(&client, &library_id, "owner", "contraseña-1", false, false).await.expect("login");
            let first = sync(&client).await.expect("first sync");
            assert!(first.downloaded >= 2, "{first:?}");
        });
        let copy = directory(&client).expect("directory").join(folder_name(&library_id, "x")).join("Biblioteca");
        assert_eq!(std::fs::read_to_string(copy.join("Notas/a.md")).expect("a"), "uno");
        assert_eq!(std::fs::read_to_string(copy.join(".notia/ink/Notas/a.md.json")).expect("ink"), "{\"strokes\":[]}");
        // The copy built its database from the host's rows, in WAL, and no
        // half-built database is left aside.
        let database_file = copy.join(".notia/notia.db");
        assert!(database_file.is_file(), "the copy has its database");
        assert!(!copy.join(".notia/notia.db.building").exists());
        let mode: String = rusqlite::Connection::open(&database_file)
            .expect("copy database")
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal mode");
        assert_eq!(mode, "wal");
        let built: CopyRecord = read_json(&record_path(&client, &library_id).expect("record"));
        assert_eq!(built.database_protocol, DATABASE_PROTOCOL);

        // A first copy cut short: the record lost the files and one of them
        // was written halfway (newer and shorter). The host's comes back and
        // nothing goes up.
        let record_file = record_path(&client, &library_id).expect("record");
        let mut record: CopyRecord = read_json(&record_file);
        record.files.clear();
        write_json(&record_file, &record).expect("cut short");
        write(&copy.join("Notas/a.md"), "u", base_ms + 5_000);
        crate::host::async_runtime::block_on(async {
            let resumed = sync(&client).await.expect("resumed");
            assert_eq!((resumed.uploaded, resumed.downloaded), (0, 1), "{resumed:?}");
        });
        assert_eq!(std::fs::read_to_string(copy.join("Notas/a.md")).expect("a again"), "uno");
        assert_eq!(std::fs::read_to_string(library.join("Notas/a.md")).expect("host a"), "uno");

        // Offline: the copy edits a.md and adds c.md; the host edits b.md.
        write(&copy.join("Notas/a.md"), "uno en la copia", base_ms + 10_000);
        write(&copy.join("c.md"), "nuevo", base_ms + 10_000);
        write(&library.join("b.md"), "dos en el host", base_ms + 20_000);
        // Offline, the copy's configuration changes a setting and turns
        // Telegram on (sealed with the library's key, as the copy does).
        let unlocked = crate::config_vault::unlocked(&host, &library_id).expect("unlocked host");
        let offline_config = serde_json::json!({
            "version": 1,
            "panelDesplegable": { "refreshIntervalMs": 60_000 },
            "telegram": { "enabled": true, "botToken": "1:abc" },
        });
        let sealed = crate::config_crypto::seal_config(&unlocked.key, &unlocked.wrapped, &offline_config.to_string()).expect("seal");
        let config_path = copy.join(".notia/notiaConfig.json");
        write(&config_path, &crate::backend::config_envelope::serialize_envelope(&sealed).expect("envelope"), base_ms + 10_000);
        crate::host::async_runtime::block_on(async {
            let status = sync(&client).await.expect("reconcile");
            assert_eq!((status.uploaded, status.downloaded), (3, 1), "{status:?}");
        });
        let host_config = crate::library_config::read_library_config(&host, &library_id).expect("read").expect("config");
        assert_eq!(host_config["panelDesplegable"]["refreshIntervalMs"], 60_000);
        assert_ne!(host_config["telegram"]["enabled"], true, "a copy never turns Telegram on");
        assert_eq!(std::fs::read_to_string(library.join("Notas/a.md")).expect("host a"), "uno en la copia");
        assert_eq!(std::fs::read_to_string(library.join("c.md")).expect("host c"), "nuevo");
        assert_eq!(std::fs::read_to_string(copy.join("b.md")).expect("copy b"), "dos en el host");

        // Both edit the same line of a.md: nothing is lost, both versions
        // stay in the note on both sides and the conflict is listed.
        write(&copy.join("Notas/a.md"), "copia vieja", base_ms + 30_000);
        write(&library.join("Notas/a.md"), "host nuevo", base_ms + 40_000);
        // A deletion on the host reaches the copy.
        std::fs::remove_file(library.join("b.md")).expect("delete");
        crate::host::async_runtime::block_on(async { sync(&client).await.expect("conflict") });
        let on_copy = std::fs::read_to_string(copy.join("Notas/a.md")).expect("copy a");
        assert!(on_copy.contains("copia vieja") && on_copy.contains("host nuevo"), "{on_copy}");
        assert_eq!(std::fs::read_to_string(library.join("Notas/a.md")).expect("host a"), on_copy);
        assert!(file_conflicts(&client, &library_id).iter().any(|conflict| conflict.path == "Notas/a.md" && conflict.merged));
        assert!(!copy.join("b.md").exists());

        // An edit on one side only travels as it is.
        write(&copy.join("Notas/a.md"), "copia más nueva", base_ms + 60_000);
        crate::host::async_runtime::block_on(async { sync(&client).await.expect("one side") });
        assert_eq!(std::fs::read_to_string(library.join("Notas/a.md")).expect("host a"), "copia más nueva");

        // The database: rows travel both ways. Offline each side adds a
        // note and both change the shared one; the newest change wins.
        let host_db = crate::database::open_library_connection(&library.to_string_lossy()).expect("host database");
        let copy_db = crate::database::open_copy_database_file(&copy.join(".notia/notia.db")).expect("copy database");
        let note = "INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES (?1, 'user-owner', ?2, 'x', 'x')";
        let text = |db: &rusqlite::Connection, id: &str| -> Option<String> {
            db.query_row("SELECT text FROM agenda_notes WHERE id = ?1", [id], |row| row.get(0)).ok()
        };
        host_db.execute(note, ["compartida", "original"]).expect("shared note");
        crate::host::async_runtime::block_on(async {
            let status = sync(&client).await.expect("rows down");
            assert!(status.rows_downloaded >= 1, "{status:?}");
        });
        assert_eq!(text(&copy_db, "compartida").as_deref(), Some("original"));
        copy_db.execute(note, ["de-la-copia", "sin conexión"]).expect("copy note");
        host_db.execute(note, ["del-host", "en el host"]).expect("host note");
        copy_db.execute("UPDATE agenda_notes SET text = 'copia más nueva' WHERE id = 'compartida'", []).expect("copy edit");
        host_db.execute("UPDATE agenda_notes SET text = 'host anterior' WHERE id = 'compartida'", []).expect("host edit");
        let at = |db: &rusqlite::Connection, ms: i64| {
            db.execute_batch(&format!(
                "UPDATE _sync_versions SET changed_at = {ms} WHERE table_name = 'agenda_notes' AND entity_id = json_array('compartida');
                 UPDATE _sync_outbox SET created_at = {ms} WHERE table_name = 'agenda_notes' AND entity_id = json_array('compartida');"
            ))
            .expect("time");
        };
        at(&copy_db, base_ms + 2_000);
        at(&host_db, base_ms + 1_000);
        crate::host::async_runtime::block_on(async {
            let status = sync(&client).await.expect("rows both ways");
            assert!(status.rows_uploaded == 2 && status.rows_downloaded >= 1, "{status:?}");
        });
        for db in [&host_db, &copy_db] {
            assert_eq!(text(db, "compartida").as_deref(), Some("copia más nueva"));
            assert_eq!(text(db, "de-la-copia").as_deref(), Some("sin conexión"));
            assert_eq!(text(db, "del-host").as_deref(), Some("en el host"));
        }
        assert!(!crate::sync_outbox::has_pending(&copy_db).expect("pending"), "the host confirmed the copy's outbox");
        drop((host_db, copy_db));

        // The copy is marked with its library; another library's copy is refused.
        let mark = copy.join(".notia").join("notia-copy.json");
        assert!(std::fs::read_to_string(&mark).expect("mark").contains(&library_id));
        std::fs::write(&mark, r#"{"hostLibraryId":"otra"}"#).expect("other mark");
        let refused = crate::host::async_runtime::block_on(sync(&client));
        assert!(refused.is_err_and(|error| error.message.contains("otra biblioteca")));
        std::fs::write(&mark, format!(r#"{{"hostLibraryId":"{library_id}"}}"#)).expect("mark back");

        // The host gives the library a new id (its catalog made again): the
        // copy goes on under it, with what each side changed meanwhile.
        let new_id = uuid::Uuid::new_v4().to_string();
        let catalog_file = root.join("host").join("library-catalog.json");
        let catalog = std::fs::read_to_string(&catalog_file).expect("catalog").replace(&library_id, &new_id);
        std::fs::write(&catalog_file, catalog).expect("catalog with the new id");
        host.state::<crate::library_registry::LibraryBindingRegistry>()
            .register_desktop_root(&new_id, &library)
            .expect("binding of the new id");
        write(&copy.join("Notas/a.md"), "copia con el id nuevo", base_ms + 70_000);
        write(&library.join("c.md"), "host con el id nuevo", base_ms + 70_000);
        crate::host::async_runtime::block_on(async {
            // The sign-in starts a sync in the background; this one waits for it.
            crate::host_client::auth_login(&client, &new_id, "owner", "contraseña-1", false, false).await.expect("login again");
            sync(&client).await.expect("sync under the new id");
        });
        assert_eq!(std::fs::read_to_string(library.join("Notas/a.md")).expect("host a"), "copia con el id nuevo");
        assert_eq!(std::fs::read_to_string(copy.join("c.md")).expect("copy c"), "host con el id nuevo");
        assert!(std::fs::read_to_string(&mark).expect("mark").contains(&new_id));
        assert!(!record_path(&client, &library_id).expect("old record").exists());
        let record: CopyRecord = read_json(&record_path(&client, &new_id).expect("record"));
        assert!(record.database_id.is_some() && record.folder.as_deref() == Some(copy.as_path()), "{record:?}");
        let current: CurrentCopy = read_json(&directory(&client).expect("directory").join(CURRENT_FILE));
        assert_eq!(current.library_id, new_id);
        assert!(copy_ready(&client));

        stop.stop();
        drop(host);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The window of a client always works on the copy: it opens at once,
    /// with or without the host, changes there, and the sync takes the
    /// changes both ways while it stays open.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn the_window_works_on_the_copy_and_it_syncs_while_open() {
        use crate::backend::connection::{ConnectionSettings, RunMode};
        use crate::host::{AppPaths, HostPorts};

        let root = std::env::temp_dir().join(format!("notia-open-copy-{}", uuid::Uuid::new_v4()));
        let (host, port, stop, library_id) = crate::host_client::test_host::start(&root);
        let library = root.join("Biblioteca");
        std::fs::write(library.join("nota.md"), "hola").expect("note");
        let client = crate::create_app(AppPaths::new(Some(root.join("client")), None), HostPorts::default());
        client.manage(crate::mobile_directory_picker::AndroidDirectoryPickerState::empty());
        let settings = ConnectionSettings { mode: RunMode::Client, host_address: format!("127.0.0.1:{port}"), ..ConnectionSettings::default() };
        crate::connection::store(&client, &settings).expect("settings");
        let open = || {
            let opened = crate::host::async_runtime::block_on(crate::connection::client_open(client.clone())).expect("open");
            serde_json::to_value(&opened).expect("json")
        };

        // Without a copy, the window first signs in with the host.
        assert_eq!(open()["opening"], "first-sync");
        crate::host::async_runtime::block_on(async {
            crate::host_client::auth_login(&client, &library_id, "owner", "contraseña-1", false, false).await.expect("login");
            sync(&client).await.expect("first copy");
        });
        assert!(copy_ready(&client));

        // The copy opens with the host answering, signed in with the
        // session of the first copy.
        assert_eq!(open()["opening"], "copy");
        assert!(is_open(&client));
        let copy_id = crate::library_catalog::selected_library(&client).expect("the copy is selected").id;
        let payload = serde_json::from_value(json!({ "libraryId": copy_id })).expect("payload");
        let status = serde_json::to_value(crate::app_auth::app_auth_status(&client, payload).expect("status")).expect("json");
        assert_eq!(status["state"], "unlocked");

        // The window changes the copy; the next sync takes it to the host,
        // and what the host changed comes down.
        let record: CopyRecord = read_json(&record_path(&client, &library_id).expect("record"));
        let folder = record.folder.expect("copy folder");
        std::fs::write(folder.join("nota.md"), "hola desde la copia").expect("edit");
        let database = crate::database::open_library_connection(&folder.to_string_lossy()).expect("copy database");
        database
            .execute("INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES ('n', 'user-owner', 'en la copia', 'x', 'x')", [])
            .expect("write on the copy");
        drop(database);
        std::fs::write(library.join("del-host.md"), "nuevo").expect("host file");
        crate::host::async_runtime::block_on(async {
            let status = sync(&client).await.expect("sync while open");
            assert!(status.uploaded >= 1 && status.downloaded >= 1 && status.rows_uploaded >= 1, "{status:?}");
        });
        assert_eq!(std::fs::read_to_string(library.join("nota.md")).expect("host note"), "hola desde la copia");
        assert_eq!(std::fs::read_to_string(folder.join("del-host.md")).expect("copy file"), "nuevo");
        let host_db = crate::database::open_library_connection(&library.to_string_lossy()).expect("host database");
        let text: String = host_db.query_row("SELECT text FROM agenda_notes WHERE id = 'n'", [], |row| row.get(0)).expect("row");
        assert_eq!(text, "en la copia");
        drop(host_db);

        // The password changes on the host: the copy still has the old one,
        // and signing in with the new one brings it before opening.
        crate::app_auth::host_change_password(&host, "owner", "contraseña-1", "contraseña-2").expect("new password");
        let library_payload = serde_json::from_value(json!({ "libraryId": copy_id })).expect("payload");
        crate::app_auth::app_auth_logout(&client, library_payload).expect("sign out of the copy");
        let login = serde_json::from_value(json!({ "libraryId": copy_id, "username": "owner", "password": "contraseña-2" })).expect("login");
        let signed_in = crate::host::async_runtime::block_on(crate::app_auth::backend_app_auth_login(client.clone(), login)).expect("new password");
        assert_eq!(signed_in["state"], "unlocked");

        // Without the host the copy still opens at once.
        stop.stop();
        drop(host);
        let started = std::time::Instant::now();
        assert_eq!(open()["opening"], "copy");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));

        // Back to Host mode, the copy closes.
        close_copy(&client).expect("close");
        assert!(!is_open(&client));
        let _ = std::fs::remove_dir_all(&root);
    }
}
