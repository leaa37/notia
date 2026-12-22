//! What a host gives the copy of a «Con copia» client (`host_mirror`):
//! the list of the library's files with their size and modification time,
//! writes and deletions of single files, and the database row by row
//! (`sync_outbox`): its rows for a first copy, its feed of changes and the
//! changes a copy pushes. The database file itself never travels. Files are
//! downloaded through `/api/file`.
//!
//! Only the files `mirror_sync::is_synced_path` accepts travel, and every
//! path is checked to stay inside the library.

use std::path::{Path, PathBuf};

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::backend::mirror_sync::{is_synced_path, FileStamp};
use crate::backend::{BackendError, BackendErrorCode, LogicalPathDto};
use crate::host::{AppHandle, Manager};
use crate::library_registry::{LibraryBindingRegistry, LibraryBindingRoot};

/// Largest file a client uploads (it travels in base64 inside a command).
pub(crate) const MAX_SYNC_UPLOAD_BYTES: u64 = 24 * 1024 * 1024;
const MAX_SYNC_FILES: usize = 100_000;
const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncFile {
    pub(crate) path: String,
    #[serde(flatten)]
    pub(crate) stamp: FileStamp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncManifest {
    /// Folder of the library on the host, to download its files.
    pub(crate) root: String,
    pub(crate) files: Vec<SyncFile>,
    /// The database, when the library has one.
    pub(crate) database: Option<FileStamp>,
    /// Id of the host's database (`sync_outbox`): the identity of the
    /// library whatever id the catalog gives it.
    #[serde(default)]
    pub(crate) database_id: Option<String>,
    /// Where the host's journal of changed files is now: the copy sends it
    /// back as `since` to get only what changed after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<FilesRevision>,
    /// With `since` answered from the journal: the paths (files or
    /// folders) that changed; `files` holds what is under them now, and
    /// anything else under them is gone. `None`: `files` is everything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scopes: Option<Vec<String>>,
}

/// A position of the host's journal of changed files (`sync_signal`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FilesRevision {
    pub(crate) epoch: String,
    pub(crate) revision: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncLibraryPayload {
    library_id: String,
    /// The computer that syncs, for deciding which one runs the library's
    /// services (`device_role`). Android sends none.
    #[serde(default)]
    device: Option<crate::backend::connection::DevicePower>,
    /// The copy's last complete manifest: only what changed after it.
    #[serde(default)]
    since: Option<FilesRevision>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncWritePayload {
    library_id: String,
    path: String,
    content_base64: String,
    modified_ms: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncDeletePayload {
    library_id: String,
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncMovePayload {
    library_id: String,
    from: String,
    to: String,
}

/// Most row changes in one request, either way.
pub(crate) const MAX_ROW_CHANGES: usize = 500;
/// Longest `clientId` a copy sends (its database makes 32 hex characters).
const MAX_CLIENT_ID: usize = 64;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DatabaseSnapshotPayload {
    library_id: String,
    /// Where the previous page stopped; `None` for the first one.
    #[serde(default)]
    after: Option<crate::sync_outbox::SnapshotCursor>,
}

/// One page of the host's rows for a first copy.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DatabaseSnapshot {
    #[serde(flatten)]
    pub(crate) page: crate::sync_outbox::SnapshotPage,
    /// The last change of the host's feed when this page was read: after the
    /// first copy, the copy pulls the feed from the first page's cursor, so
    /// a row changed while the pages travel comes again.
    pub(crate) feed_cursor: i64,
    pub(crate) database_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DatabaseChangesPayload {
    library_id: String,
    since: i64,
    /// The host database the copy follows; another one needs a first copy.
    database_id: Option<String>,
    /// The copy's database: its own changes are not sent back.
    #[serde(default)]
    client_id: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DatabaseChanges {
    #[serde(flatten)]
    pub(crate) batch: crate::sync_outbox::FeedBatch,
    /// The copy follows another database, or a newer one than this host's:
    /// it needs a first copy again.
    #[serde(default)]
    pub(crate) reset: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DatabasePushPayload {
    library_id: String,
    client_id: String,
    changes: Vec<crate::sync_outbox::OutboxEntry>,
}

/// What the host did with a pushed batch. `acknowledged` is the last outbox
/// id of the batch: the copy purges its outbox up to it. Rows that could not
/// be applied are confirmed too; sending them again would fail the same way.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DatabasePushReply {
    #[serde(flatten)]
    pub(crate) report: crate::sync_outbox::ApplyReport,
    pub(crate) acknowledged: i64,
}

fn storage(message: &str) -> BackendError {
    BackendError::new(BackendErrorCode::Storage, message, true)
}

fn library_root(app: &AppHandle, library_id: &str) -> Result<PathBuf, BackendError> {
    match app.state::<LibraryBindingRegistry>().lookup(library_id)?.root {
        Some(LibraryBindingRoot::Desktop { canonical_root }) => Ok(canonical_root),
        _ => Err(BackendError::new(
            BackendErrorCode::Unsupported,
            "Solo un host de Windows o Linux comparte su biblioteca.",
            false,
        )),
    }
}

/// The folder of the library this host serves now (canonical).
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
pub(crate) fn served_root(app: &AppHandle) -> Option<PathBuf> {
    let library = crate::library_catalog::selected_library(app)?;
    library_root(app, &library.id).ok()
}

/// Size and modification time of a file.
pub(crate) fn stamp_of(metadata: &std::fs::Metadata) -> FileStamp {
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or_default();
    FileStamp { size: metadata.len(), modified_ms }
}

/// Files of `root` the copy keeps, by logical path. Hidden folders other
/// than `.notia` and `.agent` are not entered; links are not followed.
pub(crate) fn synced_files(root: &Path) -> Result<Vec<SyncFile>, BackendError> {
    let mut files = Vec::new();
    walk(root, "", 0, &mut files)?;
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

fn walk(directory: &Path, prefix: &str, depth: usize, files: &mut Vec<SyncFile>) -> Result<(), BackendError> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    let Ok(children) = std::fs::read_dir(directory) else {
        return Ok(());
    };
    for child in children.filter_map(Result::ok) {
        let name = child.file_name().to_string_lossy().into_owned();
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        let Ok(metadata) = std::fs::symlink_metadata(child.path()) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            let enters = !name.starts_with('.') || (prefix.is_empty() && (name == ".notia" || name == ".agent"));
            if enters {
                walk(&child.path(), &path, depth + 1, files)?;
            }
            continue;
        }
        if !is_synced_path(&path) || LogicalPathDto::new(&path).is_err() {
            continue;
        }
        if files.len() >= MAX_SYNC_FILES {
            return Err(BackendError::new(BackendErrorCode::Unsupported, "La biblioteca tiene demasiados archivos para copiarla.", false));
        }
        files.push(SyncFile { path, stamp: stamp_of(&metadata) });
    }
    Ok(())
}

/// A logical path that travels between a copy and its host.
pub(crate) fn check_synced_path(path: &str) -> Result<LogicalPathDto, BackendError> {
    let logical = LogicalPathDto::new(path)?;
    if !is_synced_path(logical.as_str()) {
        return Err(BackendError::invalid_input("Ese archivo no se sincroniza."));
    }
    Ok(logical)
}

/// `root` joined with a synced logical path, refused when it leaves `root`.
pub(crate) fn synced_target(root: &Path, path: &str) -> Result<PathBuf, BackendError> {
    let logical = check_synced_path(path)?;
    let target = logical.as_str().split('/').fold(root.to_path_buf(), |path, segment| path.join(segment));
    // An existing folder on the way must not be a link out of the library.
    let mut existing = target.parent().map(Path::to_path_buf);
    while let Some(folder) = existing {
        if folder.exists() {
            let canonical = std::fs::canonicalize(&folder).map_err(|_| storage("No se pudo resolver la carpeta."))?;
            if !canonical.starts_with(root) {
                return Err(BackendError::invalid_input("El archivo queda fuera de la biblioteca."));
            }
            break;
        }
        existing = folder.parent().map(Path::to_path_buf);
    }
    Ok(target)
}

/// Writes `bytes` at `target` with the given modification time.
pub(crate) fn write_synced(target: &Path, bytes: &[u8], modified_ms: i64) -> Result<FileStamp, BackendError> {
    let parent = target.parent().ok_or_else(|| storage("No se pudo resolver la carpeta."))?;
    std::fs::create_dir_all(parent).map_err(|_| storage("No se pudo crear la carpeta."))?;
    let temporary = parent.join(format!(".notia-sync-{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(&temporary, bytes).map_err(|_| storage("No se pudo guardar el archivo."))?;
    if let Ok(time) = u64::try_from(modified_ms).map(|ms| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms)) {
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&temporary) {
            let _ = file.set_modified(time);
        }
    }
    std::fs::rename(&temporary, target).map_err(|_| {
        let _ = std::fs::remove_file(&temporary);
        storage("No se pudo guardar el archivo.")
    })?;
    std::fs::metadata(target).map(|metadata| stamp_of(&metadata)).map_err(|_| storage("No se pudo leer el archivo."))
}

/// Deletes `target` and the folders it leaves empty, up to `root`.
pub(crate) fn delete_synced(root: &Path, target: &Path) -> Result<(), BackendError> {
    match std::fs::remove_file(target) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(storage("No se pudo borrar el archivo.")),
    }
    prune_empty_folders(root, target.parent());
    Ok(())
}

// ---------- Commands of the host ----------

pub(crate) fn host_sync_manifest(app: &AppHandle, payload: SyncLibraryPayload) -> Result<SyncManifest, BackendError> {
    let root = library_root(app, &payload.library_id)?;
    if let Some(device) = payload.device {
        crate::device_role::note_client(app, device);
    }
    let database_file = root.join(".notia").join("notia.db");
    let database = std::fs::metadata(&database_file).ok().map(|metadata| stamp_of(&metadata));
    let database_id = database.is_some().then(|| stored_database_id(&database_file)).flatten();
    // Taken before listing: what changes while listing comes next time.
    let (revision, changed) = journal(&root, payload.since.as_ref());
    let (files, scopes) = match changed {
        Some(scopes) => {
            let mut files = Vec::new();
            for scope in &scopes {
                files_under(&root, scope, &mut files)?;
            }
            files.sort_by(|left, right| left.path.cmp(&right.path));
            (files, Some(scopes))
        }
        None => (synced_files(&root)?, None),
    };
    Ok(SyncManifest { root: plain_root(&root), files, database, database_id, revision, scopes })
}

/// The journal of changed files of `root` (watched from the first call),
/// and what changed after `since` when the journal can tell.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn journal(root: &Path, since: Option<&FilesRevision>) -> (Option<FilesRevision>, Option<Vec<String>>) {
    crate::sync_signal::watch_folder(root, || false);
    let revision = crate::sync_signal::journal_position(root).map(|(epoch, revision)| FilesRevision { epoch, revision });
    let changed = since
        .and_then(|since| crate::sync_signal::changed_since(root, &since.epoch, since.revision))
        .map(|paths| paths.into_iter().collect());
    (revision, changed)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn journal(_root: &Path, _since: Option<&FilesRevision>) -> (Option<FilesRevision>, Option<Vec<String>>) {
    (None, None)
}

/// The synced files at `scope` (a file, or every file under a folder).
pub(crate) fn files_under(root: &Path, scope: &str, files: &mut Vec<SyncFile>) -> Result<(), BackendError> {
    if LogicalPathDto::new(scope).is_err() {
        return Ok(());
    }
    let target = root.join(scope);
    let Ok(metadata) = std::fs::symlink_metadata(&target) else {
        return Ok(());
    };
    if metadata.file_type().is_symlink() {
        return Ok(());
    }
    if metadata.is_dir() {
        let depth = scope.split('/').count();
        return walk(&target, scope, depth, files);
    }
    if is_synced_path(scope) {
        files.push(SyncFile { path: scope.to_string(), stamp: stamp_of(&metadata) });
    }
    Ok(())
}

/// The id the database already carries, read as it is (no migration): a
/// database from before the row log has none.
fn stored_database_id(database_file: &Path) -> Option<String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = rusqlite::Connection::open_with_flags(database_file, flags).ok()?;
    crate::sync_outbox::database_id(&connection).ok().flatten()
}

/// The root as clients join paths to it: a Windows canonical path loses
/// its verbatim prefix (`\\?\`), which does not accept `/` as separator.
fn plain_root(root: &Path) -> String {
    let text = root.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => text.into_owned(),
    }
}

/// The host's database, migrated (with its outbox).
#[cfg(any(target_os = "android", target_os = "ios"))]
fn host_database(_root: &Path) -> Result<rusqlite::Connection, BackendError> {
    Err(BackendError::new(BackendErrorCode::Unsupported, "Solo un host de Windows o Linux comparte su biblioteca.", false))
}

/// The host's database, migrated (with its outbox).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn host_database(root: &Path) -> Result<crate::database::LibraryConnection, BackendError> {
    crate::database::open_library_connection(&root.to_string_lossy()).map_err(|message| storage(&message))
}

fn database_error(_: rusqlite::Error) -> BackendError {
    storage("No se pudo leer o escribir la base de datos de la biblioteca.")
}

/// One page of the host's rows, for a copy that builds its database
/// (`sync_outbox::snapshot_page`).
pub(crate) fn host_sync_database_snapshot(app: &AppHandle, payload: DatabaseSnapshotPayload) -> Result<Option<DatabaseSnapshot>, BackendError> {
    let root = library_root(app, &payload.library_id)?;
    if !root.join(".notia").join("notia.db").is_file() {
        return Ok(None);
    }
    let connection = host_database(&root)?;
    let feed_cursor = crate::sync_outbox::last_id(&connection).map_err(database_error)?;
    let page = crate::sync_outbox::snapshot_page(&connection, payload.after.as_ref(), MAX_ROW_CHANGES).map_err(database_error)?;
    let database_id = crate::sync_outbox::database_id(&connection).map_err(database_error)?;
    Ok(Some(DatabaseSnapshot { page, feed_cursor, database_id }))
}

/// The changes of the host's feed after `since`, without the copy's own.
pub(crate) fn host_sync_database_changes(app: &AppHandle, payload: DatabaseChangesPayload) -> Result<DatabaseChanges, BackendError> {
    let client_id = payload.client_id.as_deref().map(checked_client_id).transpose()?;
    let root = library_root(app, &payload.library_id)?;
    let connection = host_database(&root)?;
    let database_id = crate::sync_outbox::database_id(&connection).map_err(database_error)?;
    let last = crate::sync_outbox::last_id(&connection).map_err(database_error)?;
    if payload.database_id.is_none() || payload.database_id != database_id || payload.since > last {
        return Ok(DatabaseChanges { reset: true, ..DatabaseChanges::default() });
    }
    let batch = crate::sync_outbox::feed_since(&connection, payload.since, MAX_ROW_CHANGES, client_id).map_err(database_error)?;
    Ok(DatabaseChanges { batch, reset: false })
}

/// The changes a copy made: the newest change of each row wins, and what is
/// applied enters the host's feed for the other copies.
pub(crate) fn host_sync_database_push(app: &AppHandle, payload: DatabasePushPayload) -> Result<DatabasePushReply, BackendError> {
    if payload.changes.len() > MAX_ROW_CHANGES {
        return Err(BackendError::invalid_input("Demasiados cambios de la base en un solo pedido."));
    }
    let client_id = checked_client_id(&payload.client_id)?;
    // Each change is recorded as the copy's: an entry claiming another
    // origin is refused.
    if payload.changes.iter().any(|change| change.client_id != client_id) {
        return Err(BackendError::invalid_input("Los cambios no corresponden a la copia que los envía."));
    }
    let root = library_root(app, &payload.library_id)?;
    let connection = host_database(&root)?;
    let report = crate::sync_outbox::apply_remote(&connection, &payload.changes, true).map_err(database_error)?;
    let acknowledged = payload.changes.iter().map(|change| change.id).max().unwrap_or_default();
    // The host's own window shows what a copy changed.
    if report.applied > 0 {
        crate::host_mirror::announce_tables(app, &report.tables);
        crate::sync_signal::note_change();
    }
    Ok(DatabasePushReply { report, acknowledged })
}

/// The id of a copy's database, as it may travel.
fn checked_client_id(client_id: &str) -> Result<&str, BackendError> {
    let valid = !client_id.is_empty() && client_id.len() <= MAX_CLIENT_ID && client_id.chars().all(|character| character.is_ascii_alphanumeric());
    if valid {
        Ok(client_id)
    } else {
        Err(BackendError::invalid_input("La copia no se identificó correctamente."))
    }
}

pub(crate) fn host_sync_write(app: &AppHandle, payload: SyncWritePayload) -> Result<SyncFile, BackendError> {
    let root = library_root(app, &payload.library_id)?;
    let target = synced_target(&root, &payload.path)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.content_base64.as_bytes())
        .map_err(|_| BackendError::invalid_input("El contenido del archivo no es válido."))?;
    if bytes.len() as u64 > MAX_SYNC_UPLOAD_BYTES {
        return Err(BackendError::invalid_input("El archivo supera el tamaño que se sincroniza."));
    }
    // The configuration keeps what only the host decides (Telegram).
    if payload.path == crate::backend::library_config::LIBRARY_CONFIG_LOGICAL_PATH {
        let text = String::from_utf8(bytes).map_err(|_| BackendError::invalid_input("La configuración no es texto válido."))?;
        crate::library_config::merge_client_config(app, &payload.library_id, &text)?;
        let metadata = std::fs::metadata(&target).map_err(|_| storage("No se pudo leer la configuración."))?;
        return Ok(SyncFile { path: payload.path, stamp: stamp_of(&metadata) });
    }
    let stamp = write_synced(&target, &bytes, payload.modified_ms)?;
    announce_file(app, &root, &payload.path);
    Ok(SyncFile { path: payload.path, stamp })
}

/// Largest file a copy uploads as it is (`PUT /api/sync/upload`).
pub(crate) const MAX_SYNC_STREAM_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Largest configuration read whole to merge it.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;

/// A file a copy uploads as it is, without base64 and without loading it
/// whole: the body (`length` bytes, starting with `first`) goes to a
/// temporary file next to the target, which then takes its place. The
/// configuration goes through `merge_client_config`, as in `host_sync_write`.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
pub(crate) fn host_sync_upload(
    app: &AppHandle,
    library_id: &str,
    path: &str,
    modified_ms: i64,
    length: u64,
    first: &[u8],
    rest: &mut dyn std::io::Read,
) -> Result<SyncFile, BackendError> {
    use std::io::{Read, Write};
    if length > MAX_SYNC_STREAM_BYTES {
        return Err(BackendError::invalid_input("El archivo supera el tamaño que se sincroniza."));
    }
    let root = library_root(app, library_id)?;
    let target = synced_target(&root, path)?;
    let mut body = first.chain(rest).take(length);
    if path == crate::backend::library_config::LIBRARY_CONFIG_LOGICAL_PATH {
        if length > MAX_CONFIG_BYTES {
            return Err(BackendError::invalid_input("La configuración es demasiado grande."));
        }
        let mut text = String::new();
        body.read_to_string(&mut text).map_err(|_| BackendError::invalid_input("La configuración no es texto válido."))?;
        crate::library_config::merge_client_config(app, library_id, &text)?;
        let metadata = std::fs::metadata(&target).map_err(|_| storage("No se pudo leer la configuración."))?;
        return Ok(SyncFile { path: path.to_string(), stamp: stamp_of(&metadata) });
    }
    let parent = target.parent().ok_or_else(|| storage("No se pudo resolver la carpeta."))?;
    std::fs::create_dir_all(parent).map_err(|_| storage("No se pudo crear la carpeta."))?;
    let temporary = parent.join(format!(".notia-sync-{}.tmp", uuid::Uuid::new_v4()));
    let written = (|| -> Result<(), BackendError> {
        let mut file = std::fs::File::create(&temporary).map_err(|_| storage("No se pudo guardar el archivo."))?;
        let copied = std::io::copy(&mut body, &mut file).map_err(|_| storage("Se cortó la subida del archivo."))?;
        if copied != length {
            return Err(storage("Se cortó la subida del archivo."));
        }
        file.flush().map_err(|_| storage("No se pudo guardar el archivo."))?;
        if let Ok(time) = u64::try_from(modified_ms).map(|ms| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms)) {
            let _ = file.set_modified(time);
        }
        Ok(())
    })();
    if let Err(error) = written.and_then(|()| std::fs::rename(&temporary, &target).map_err(|_| storage("No se pudo guardar el archivo."))) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    announce_file(app, &root, path);
    let metadata = std::fs::metadata(&target).map_err(|_| storage("No se pudo leer el archivo."))?;
    Ok(SyncFile { path: path.to_string(), stamp: stamp_of(&metadata) })
}

pub(crate) fn host_sync_delete(app: &AppHandle, payload: SyncDeletePayload) -> Result<(), BackendError> {
    let root = library_root(app, &payload.library_id)?;
    let target = synced_target(&root, &payload.path)?;
    delete_synced(&root, &target)?;
    announce_file(app, &root, &payload.path);
    Ok(())
}

/// A copy renamed or moved a file: the host renames its own, keeping what
/// the host changed in it meanwhile (the next sync brings that change to
/// the new path), instead of a deletion and a new file that would leave
/// the old one back when the host had edited it.
pub(crate) fn host_sync_move(app: &AppHandle, payload: SyncMovePayload) -> Result<SyncFile, BackendError> {
    let root = library_root(app, &payload.library_id)?;
    let config = crate::backend::library_config::LIBRARY_CONFIG_LOGICAL_PATH;
    if payload.from == config || payload.to == config {
        return Err(BackendError::invalid_input("La configuración de la biblioteca no se mueve."));
    }
    let from = synced_target(&root, &payload.from)?;
    let to = synced_target(&root, &payload.to)?;
    if !from.is_file() {
        return Err(BackendError::new(BackendErrorCode::NotFound, "El archivo ya no está en el host.", false));
    }
    if to.exists() {
        return Err(BackendError::new(BackendErrorCode::Conflict, "Ya hay un archivo con ese nombre en el host.", false));
    }
    let parent = to.parent().ok_or_else(|| storage("No se pudo resolver la carpeta."))?;
    std::fs::create_dir_all(parent).map_err(|_| storage("No se pudo crear la carpeta."))?;
    std::fs::rename(&from, &to).map_err(|_| storage("No se pudo mover el archivo."))?;
    prune_empty_folders(&root, from.parent());
    announce_file(app, &root, &payload.from);
    announce_file(app, &root, &payload.to);
    let metadata = std::fs::metadata(&to).map_err(|_| storage("No se pudo leer el archivo."))?;
    Ok(SyncFile { path: payload.to, stamp: stamp_of(&metadata) })
}

/// Removes the folders left empty from `folder` up to `root`.
fn prune_empty_folders(root: &Path, folder: Option<&Path>) {
    let mut folder = folder.map(Path::to_path_buf);
    while let Some(current) = folder {
        if current == root || !current.starts_with(root) || std::fs::remove_dir(&current).is_err() {
            break;
        }
        folder = current.parent().map(Path::to_path_buf);
    }
}

/// The host's window and the other copies learn that a copy changed a file.
fn announce_file(app: &AppHandle, root: &Path, path: &str) {
    use crate::host::Emitter;
    let _ = app.emit(crate::filesystem::watch::LIBRARY_TREE_CHANGED_EVENT, serde_json::Value::Null);
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    crate::sync_signal::note_file_change(root, path);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (root, path);
        crate::sync_signal::note_change();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_writes_and_deletes_only_inside_the_library() {
        let base = std::env::temp_dir().join(format!("notia-host-sync-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(base.join("Biblioteca/Notas")).expect("folders");
        std::fs::create_dir_all(base.join("Biblioteca/.git")).expect("git");
        std::fs::create_dir_all(base.join("Biblioteca/.notia")).expect("notia");
        let root = std::fs::canonicalize(base.join("Biblioteca")).expect("root");
        std::fs::write(root.join("Notas/idea.md"), "hola").expect("note");
        std::fs::write(root.join(".git/config"), "x").expect("git file");
        std::fs::write(root.join(".notia/notia.db"), "db").expect("db");
        std::fs::write(root.join(".notia/notia.db.pre-v26.sqlite"), "old db").expect("db backup");
        std::fs::write(root.join(".notia/notiaConfig.json"), "{}").expect("config");
        std::fs::create_dir_all(root.join(".notia/ink/Notas")).expect("ink");
        std::fs::write(root.join(".notia/ink/Notas/idea.md.json"), "{}").expect("ink file");

        let files: Vec<String> = synced_files(&root).expect("files").into_iter().map(|file| file.path).collect();
        assert_eq!(files, vec![".notia/ink/Notas/idea.md.json", ".notia/notiaConfig.json", "Notas/idea.md"]);

        let target = synced_target(&root, "Nueva/carpeta/a.md").expect("target");
        let stamp = write_synced(&target, b"texto", 1_700_000_000_000).expect("write");
        assert_eq!(stamp, FileStamp { size: 5, modified_ms: 1_700_000_000_000 });
        delete_synced(&root, &target).expect("delete");
        assert!(!root.join("Nueva").exists(), "empty folders are removed");

        for refused in ["../fuera.md", ".notia/notia.db", ".git/config", "/abs.md", "a\\b.md"] {
            assert!(synced_target(&root, refused).is_err(), "{refused}");
        }
        assert_eq!(plain_root(Path::new(r"\\?\C:\Notas")), r"C:\Notas");
        assert_eq!(plain_root(Path::new("/home/notas")), "/home/notas");
        let _ = std::fs::remove_dir_all(&base);
    }
}
