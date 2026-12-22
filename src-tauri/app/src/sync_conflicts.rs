//! What a sync could not reconcile by itself, for Settings → General →
//! Sincronización: files changed on both sides (merged with overlapping
//! changes, or kept with a conflict copy, `host_mirror`) and rows of the
//! database (`sync_outbox::conflicts`). The person looks at them and
//! dismisses them; nothing here changes the library.

use serde::{Deserialize, Serialize};

use crate::backend::{BackendError, BackendErrorCode};
use crate::host::{AppHandle, Manager};
use crate::library_registry::{LibraryBindingRegistry, LibraryBindingRoot};

/// Rows listed at most.
const LISTED_ROWS: usize = 100;
/// Longest part of a row shown.
const SHOWN_ROW: usize = 400;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConflictsPayload {
    pub(crate) library_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DismissConflictPayload {
    pub(crate) library_id: String,
    pub(crate) kind: ConflictKind,
    pub(crate) id: String,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ConflictKind {
    File,
    Row,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConflictItem {
    kind: ConflictKind,
    id: String,
    /// What the person reads first.
    title: String,
    /// What happened and where to look.
    detail: String,
    at_ms: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConflictsView {
    items: Vec<ConflictItem>,
}

fn storage() -> BackendError {
    BackendError::new(BackendErrorCode::Storage, "No se pudieron leer los conflictos de sincronización.", true)
}

fn open(app: &AppHandle, library_id: &str) -> Result<crate::database::LibraryConnection, BackendError> {
    let binding = app.state::<LibraryBindingRegistry>().lookup(library_id)?;
    let (path, uri) = match binding.root {
        Some(LibraryBindingRoot::Desktop { canonical_root }) => (canonical_root.to_string_lossy().to_string(), None),
        Some(LibraryBindingRoot::Android { tree_uri }) => (String::new(), Some(tree_uri.as_str().to_string())),
        None => return Err(BackendError::new(BackendErrorCode::NotFound, "La biblioteca no está disponible.", true)),
    };
    crate::database::open_user_data_connection(app, &path, uri.as_deref()).map_err(|_| storage())
}

fn shown(row: Option<&str>) -> String {
    let text = row.unwrap_or("(borrada)");
    if text.len() <= SHOWN_ROW {
        return text.to_string();
    }
    let mut cut = SHOWN_ROW;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &text[..cut])
}

fn row_item(conflict: crate::sync_outbox::RowConflict) -> ConflictItem {
    let (title, detail) = match conflict.reason.as_str() {
        "constraint" => (
            format!("Una fila de {} no entró en esta base", conflict.table_name),
            format!("Choca con un valor único que ya existe acá. Quedó guardada: {}", shown(conflict.theirs.as_deref())),
        ),
        _ => (
            format!("Un cambio de este equipo en {} fue reemplazado", conflict.table_name),
            format!(
                "Llegó un cambio más nuevo del otro lado antes de enviarlo. Tu versión: {} · La que quedó: {}",
                shown(conflict.mine.as_deref()),
                shown(conflict.theirs.as_deref())
            ),
        ),
    };
    ConflictItem { kind: ConflictKind::Row, id: conflict.id.to_string(), title, detail, at_ms: conflict.at }
}

fn file_item(conflict: crate::host_mirror::FileConflict) -> ConflictItem {
    let (title, detail) = match &conflict.copy_path {
        Some(copy) => (
            format!("{} cambió en los dos lados", conflict.path),
            format!("Quedó la versión más nueva; la otra está en «{copy}»."),
        ),
        None => (
            format!("{} se combinó con cambios en las mismas líneas", conflict.path),
            "Las dos versiones de esas líneas quedaron una después de la otra en la nota: revisala y dejá la que corresponda.".to_string(),
        ),
    };
    ConflictItem { kind: ConflictKind::File, id: conflict.id, title, detail, at_ms: conflict.at_ms }
}

/// The conflicts of `library_id` on this device, newest first.
pub(crate) fn sync_conflicts(app: &AppHandle, payload: ConflictsPayload) -> Result<ConflictsView, BackendError> {
    let mut items: Vec<ConflictItem> = crate::host_mirror::file_conflicts(app, &payload.library_id).into_iter().map(file_item).collect();
    if let Ok(connection) = open(app, &payload.library_id) {
        let rows = crate::sync_outbox::conflicts(&connection, LISTED_ROWS).map_err(|_| storage())?;
        items.extend(rows.into_iter().map(row_item));
    }
    items.sort_by(|a, b| b.at_ms.cmp(&a.at_ms));
    Ok(ConflictsView { items })
}

/// Forgets a conflict the person already looked at.
pub(crate) fn sync_conflict_dismiss(app: &AppHandle, payload: DismissConflictPayload) -> Result<ConflictsView, BackendError> {
    match payload.kind {
        ConflictKind::File => crate::host_mirror::dismiss_file_conflict(app, &payload.library_id, &payload.id)?,
        ConflictKind::Row => {
            let id = payload.id.parse::<i64>().map_err(|_| BackendError::invalid_input("El conflicto no es válido."))?;
            let connection = open(app, &payload.library_id)?;
            crate::sync_outbox::dismiss_conflict(&connection, id).map_err(|_| storage())?;
        }
    }
    sync_conflicts(app, ConflictsPayload { library_id: payload.library_id })
}
