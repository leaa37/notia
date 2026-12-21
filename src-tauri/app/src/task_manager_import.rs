//! Reads the notes of the Obsidian plugin «Tareas Manager» from the library
//! itself or from a folder the person picks, on Windows and through SAF on
//! Android, and brings them to the Task Manager. The rules live in
//! `notia_backend_core::task_manager_import`; nothing in the folder changes.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;

use notia_backend_core::task_manager_import::{
    plan_import, ImportNote, ImportSource, TaskImportPlan, TaskImportPreviewDto, IMPORT_FOLDER, IMPORT_SETTINGS_PATH, MAX_IMPORT_NOTES,
};
use notia_backend_core::{BackendError, BackendErrorCode, TaskManagerReadPort};
use serde::{Deserialize, Serialize};

use crate::host::{AppHandle, Manager};
use crate::library_registry::LibraryBindingRegistry;
use crate::task_manager_commands::{
    announce_task_manager_change, apply_mutations, library_store, manager, TaskManagerBackendState, TaskManagerContextPayload,
};
use crate::task_manager_fs::{EntryKind, TaskFileSystem};

const MAX_NOTE_BYTES: usize = 512 * 1024;
const MAX_SETTINGS_BYTES: usize = 2 * 1024 * 1024;
const MAX_FOLDER_DEPTH: usize = 12;

/// Folder the person picked: a desktop path or a SAF tree URI. It stays in
/// this process and the interface only gets its token and name.
struct PickedFolder {
    token: String,
    location: String,
}

static PICKED_FOLDER: Mutex<Option<PickedFolder>> = Mutex::new(None);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportFolderDto {
    token: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportPayload {
    context: TaskManagerContextPayload,
    /// Token of a picked folder; none, the library itself.
    #[serde(default)]
    folder: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportResultDto {
    changed: bool,
    summary: String,
}

fn unreadable(message: &str) -> BackendError {
    BackendError::new(BackendErrorCode::Storage, message, true)
}

/// The library or the picked folder, as the store reads files.
type Source = (PathBuf, Rc<dyn TaskFileSystem>);

fn picked_source(app: &AppHandle, token: &str) -> Result<(Source, String), BackendError> {
    let location = PICKED_FOLDER
        .lock()
        .ok()
        .and_then(|picked| picked.as_ref().filter(|picked| picked.token == token).map(|picked| picked.location.clone()))
        .ok_or_else(|| BackendError::invalid_input("Volvé a elegir la carpeta para importar."))?;
    let name = notia_backend_core::library_tree::library_display_name(&location);
    #[cfg(target_os = "android")]
    let source: Source = (
        PathBuf::from(crate::task_manager_fs::SAF_VIRTUAL_ROOT),
        Rc::new(crate::task_manager_fs::SafTaskFileSystem::new(app.clone(), location)),
    );
    #[cfg(not(target_os = "android"))]
    let source: Source = {
        let _ = app;
        (PathBuf::from(location), crate::task_manager_fs::desktop())
    };
    Ok((source, name))
}

/// The notes of `Tareas/` and the plugin's settings. `folder_name` is the
/// name of a picked folder: it may be `Tareas` itself.
fn read_source((root, files): &Source, folder_name: &str) -> Result<ImportSource, BackendError> {
    let inside = root.join(IMPORT_FOLDER);
    let (vault, tasks) = if files.is_dir(&inside) {
        (Some(root.as_path()), inside)
    } else if folder_name.eq_ignore_ascii_case(IMPORT_FOLDER) {
        // On Android the vault above a picked `Tareas` is out of reach.
        (if cfg!(target_os = "android") { None } else { root.parent() }, root.clone())
    } else {
        return Ok(ImportSource::default());
    };
    let mut notes = Vec::new();
    read_notes(files.as_ref(), &tasks, &tasks, 0, &mut notes)?;
    let settings = vault
        .and_then(|vault| files.read(&vault.join(IMPORT_SETTINGS_PATH)))
        .filter(|bytes| bytes.len() <= MAX_SETTINGS_BYTES)
        .and_then(|bytes| String::from_utf8(bytes).ok());
    Ok(ImportSource { notes, settings })
}

fn read_notes(
    files: &dyn TaskFileSystem,
    root: &Path,
    folder: &Path,
    depth: usize,
    notes: &mut Vec<ImportNote>,
) -> Result<(), BackendError> {
    let mut entries = files
        .list_dir(folder)
        .map_err(|()| unreadable("No se pudo leer la carpeta. Revisá el permiso y volvé a elegirla."))?;
    entries.sort();
    for (path, kind) in entries {
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        match kind {
            EntryKind::Directory if depth < MAX_FOLDER_DEPTH => read_notes(files, root, &path, depth + 1, notes)?,
            EntryKind::File if name.to_ascii_lowercase().ends_with(".md") => {
                if notes.len() >= MAX_IMPORT_NOTES {
                    return Err(BackendError::invalid_input(format!("La carpeta tiene más de {MAX_IMPORT_NOTES} notas.")));
                }
                let relative = path.strip_prefix(root).ok().and_then(Path::to_str).unwrap_or(name).replace('\\', "/");
                // An unreadable note keeps its row: the preview says it stays out.
                let content = files
                    .read(&path)
                    .filter(|bytes| bytes.len() <= MAX_NOTE_BYTES)
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .unwrap_or_default();
                notes.push(ImportNote { path: relative, content });
            }
            _ => {}
        }
    }
    Ok(())
}

fn plan(app: &AppHandle, payload: ImportPayload) -> Result<(TaskImportPlan, notia_backend_core::TaskManagerContextDto), BackendError> {
    let context = payload.context.into_core()?;
    if !context.allowed_board_ids.is_empty() {
        return Err(BackendError::new(BackendErrorCode::Forbidden, "Solo se puede importar desde la aplicación.", false));
    }
    let state = app.state::<TaskManagerBackendState>();
    let registry = app.state::<LibraryBindingRegistry>();
    let manager = manager(app, &state, &registry, &context.library_id, &context.library_user_id)?;
    let (source, name) = match &payload.folder {
        Some(token) => picked_source(app, token)?,
        None => (library_store(app, &state, &registry, &context.library_id)?.storage()?, String::new()),
    };
    let notes = read_source(&source, &name)?;
    let plan = plan_import(&notes, &manager.read_snapshot(&context)?)?;
    Ok((plan, context))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, BackendError> + Send + 'static) -> Result<T, BackendError> {
    crate::host::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| BackendError::new(BackendErrorCode::Internal, "No se pudo completar la importación.", true))?
}

/// Lets the person choose the vault, or its `Tareas` folder. `None` when
/// they cancel.
pub(crate) async fn task_manager_import_pick_folder(app: AppHandle) -> Result<Option<ImportFolderDto>, BackendError> {
    blocking(move || {
        #[cfg(target_os = "android")]
        let location = crate::mobile_directory_picker::pick_android_directory_tree(app.state(), app.state(), None)
            .map_err(|message| unreadable(&message))?
            .uri;
        #[cfg(not(target_os = "android"))]
        let location = {
            use crate::host::dialog::DialogExt;
            let picked = app.dialog().file().set_title("Elegir la bóveda de Obsidian").blocking_pick_folder();
            picked
                .map(|picked| picked.into_path().map_err(|_| BackendError::invalid_input("El selector no devolvió una carpeta de este dispositivo.")))
                .transpose()?
                .map(|path| path.to_str().map(str::to_string).ok_or_else(|| BackendError::invalid_input("La ruta de la carpeta no es UTF-8 válida.")))
                .transpose()?
        };
        let Some(location) = location.filter(|location| !location.is_empty()) else {
            return Ok(None);
        };
        let folder = ImportFolderDto {
            token: uuid::Uuid::new_v4().to_string(),
            name: notia_backend_core::library_tree::library_display_name(&location),
        };
        *PICKED_FOLDER.lock().map_err(|_| unreadable("No se pudo recordar la carpeta elegida."))? =
            Some(PickedFolder { token: folder.token.clone(), location });
        Ok(Some(folder))
    })
    .await
}

/// What importing would bring; changes nothing.
pub(crate) async fn task_manager_import_preview(app: AppHandle, payload: ImportPayload) -> Result<TaskImportPreviewDto, BackendError> {
    blocking(move || Ok(plan(&app, payload)?.0.preview)).await
}

/// Imports what the folder has now that the library does not.
pub(crate) async fn task_manager_import_apply(app: AppHandle, payload: ImportPayload) -> Result<ImportResultDto, BackendError> {
    blocking(move || {
        let (plan, context) = plan(&app, payload)?;
        let state = app.state::<TaskManagerBackendState>();
        let registry = app.state::<LibraryBindingRegistry>();
        let manager = manager(&app, &state, &registry, &context.library_id, &context.library_user_id)?;
        let changed = apply_mutations(&manager, &context, plan.mutation.into_iter().collect())?;
        if changed {
            announce_task_manager_change(&app, &context.library_id);
        }
        Ok(ImportResultDto { changed, summary: plan.preview.summary })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("notia-import-{name}-{}", uuid::Uuid::new_v4()));
        let settings = root.join(IMPORT_SETTINGS_PATH);
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(settings, "{\"equipos\":[]}").unwrap();
        std::fs::create_dir_all(root.join("Tareas/Viejas/.trash")).unwrap();
        std::fs::write(root.join("Tareas/Uno.md"), "---\ntarea: Uno\n---\n").unwrap();
        std::fs::write(root.join("Tareas/Viejas/Dos.md"), "---\ntarea: Dos\n---\n").unwrap();
        std::fs::write(root.join("Tareas/Viejas/.trash/Tres.md"), "x").unwrap();
        std::fs::write(root.join("Tareas/foto.png"), "x").unwrap();
        std::fs::write(root.join("Otra.md"), "x").unwrap();
        root
    }

    #[test]
    fn the_vault_and_its_tasks_folder_read_the_same_notes() {
        let root = vault("vault");
        let from_vault = read_source(&(root.clone(), crate::task_manager_fs::desktop()), "MiBoveda").unwrap();
        assert_eq!(from_vault.notes.iter().map(|note| note.path.as_str()).collect::<Vec<_>>(), ["Uno.md", "Viejas/Dos.md"]);
        assert!(from_vault.settings.is_some());
        let from_folder = read_source(&(root.join("Tareas"), crate::task_manager_fs::desktop()), "Tareas").unwrap();
        assert_eq!(from_folder, from_vault);
        // Any other folder has nothing to bring.
        let other = read_source(&(root.join("Tareas/Viejas"), crate::task_manager_fs::desktop()), "Viejas").unwrap();
        assert_eq!(other, ImportSource::default());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_folder_not_picked_in_this_session_is_refused() {
        let app = crate::create_app(crate::host::AppPaths::default(), crate::host::HostPorts::default());
        assert!(picked_source(&app, "inventado").is_err());
    }
}
