//! Pending versions of published pages. What the Owner changes in a page
//! readers already see waits here, on this computer, until Merge writes it
//! to the note; readers keep seeing the note. One JSON file per page in the
//! app's data folder (`public-spaces/pending/<hash>.json`), so the changes
//! outlive the wiki's tab and Notia itself.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backend::{BackendError, BackendErrorCode};
use crate::host::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct PendingPage {
    pub library_id: String,
    pub path: String,
    /// Revision of the note when the first change was kept: Merge checks
    /// that nobody changed the note since.
    pub base_revision: String,
    pub content: String,
}

fn directory(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|directory| directory.join("public-spaces").join("pending"))
}

/// The file of a page: the library and the path, without telling them.
fn file(app: &AppHandle, library_id: &str, path: &str) -> Option<PathBuf> {
    let digest = Sha256::digest(format!("{library_id}\n{}", path.to_lowercase()).as_bytes());
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    directory(app).map(|directory| directory.join(format!("{name}.json")))
}

fn storage_error() -> BackendError {
    BackendError::new(BackendErrorCode::Storage, "No se pudieron guardar los cambios sin publicar.", true)
}

/// The pending version of the page at `path`, if it has one.
pub(super) fn read(app: &AppHandle, library_id: &str, path: &str) -> Option<PendingPage> {
    let bytes = std::fs::read(file(app, library_id, path)?).ok()?;
    serde_json::from_slice::<PendingPage>(&bytes).ok().filter(|page| page.library_id == library_id && page.path.eq_ignore_ascii_case(path))
}

/// The pages of the library `library_id` with a pending version, in lower
/// case: the Owner's index tags them «Merge».
pub(super) fn paths(app: &AppHandle, library_id: &str) -> std::collections::HashSet<String> {
    let Some(entries) = directory(app).and_then(|directory| std::fs::read_dir(directory).ok()) else {
        return Default::default();
    };
    entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "json"))
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .filter_map(|bytes| serde_json::from_slice::<PendingPage>(&bytes).ok())
        .filter(|page| page.library_id == library_id)
        .map(|page| page.path.to_lowercase())
        .collect()
}

/// Keeps `page`, replacing what it had: written aside and then moved, so a
/// closed Notia leaves the old version or the new one, never half of it.
pub(super) fn write(app: &AppHandle, page: &PendingPage) -> Result<(), BackendError> {
    let target = file(app, &page.library_id, &page.path).ok_or_else(storage_error)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|_| storage_error())?;
    }
    let bytes = serde_json::to_vec(page).map_err(|_| storage_error())?;
    let temporary = target.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(|_| storage_error())?;
    #[cfg(unix)]
    {
        // Unpublished text: only this account reads it.
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&temporary, &target).map_err(|_| {
        let _ = std::fs::remove_file(&temporary);
        storage_error()
    })
}

/// Forgets the pending version of the page at `path`.
pub(super) fn remove(app: &AppHandle, library_id: &str, path: &str) -> Result<(), BackendError> {
    let Some(target) = file(app, library_id, path) else {
        return Ok(());
    };
    match std::fs::remove_file(target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(BackendError::new(BackendErrorCode::Storage, "No se pudieron descartar los cambios sin publicar.", true)),
    }
}

/// Gives the pending version of the page at `path` the value the wiki just
/// set on its note (reading order, publication), so a later Merge does not
/// undo it. With `rebase: (before, after)`, a version based on the note's
/// revision `before` is now based on `after`. Without a pending version
/// nothing changes.
pub(super) fn follow_property(app: &AppHandle, library_id: &str, path: &str, key: &str, value: &str, rebase: Option<(String, String)>) -> Result<(), BackendError> {
    let Some(mut page) = read(app, library_id, path) else {
        return Ok(());
    };
    let mut changed = false;
    if let Some(content) = crate::backend::markdown_editing::with_property(&page.content, key, value).filter(|content| *content != page.content) {
        page.content = content;
        changed = true;
    }
    if let Some((_, after)) = rebase.filter(|(before, after)| *before == page.base_revision && before != after) {
        page.base_revision = after;
        changed = true;
    }
    if changed {
        write(app, &page)
    } else {
        Ok(())
    }
}
