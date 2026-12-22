//! The Owner edits a public space from its site, signed in from the computer
//! that runs Notia: pages (saved or drafts), groups, folders, the reading
//! order and what is published. Only the library's Owner signs in, and the
//! server only accepts it from this computer (`server.rs`). Every path is
//! checked here against what the space publishes; the rules are in
//! `backend-core::public_spaces::editing`.

use serde::Deserialize;
use serde_json::{json, Value};

use crate::backend::markdown_editing::with_property;
use crate::backend::page_links::{extract_link_path, resolve_link_path};
use crate::backend::public_spaces::editing::{
    chain_links, changed_links, entry_name, is_creatable_folder, is_deletable_folder, is_editable_page, is_inside, is_space_folder, linked_page,
    new_page_source, page_after_removal, page_link, parent_folder, pending_revision, plan_folder_move, plan_move, with_title, DropTarget, FIRST_PAGE_TITLE,
};
use crate::backend::public_spaces::render::links::page_url;
use crate::backend::public_spaces::{is_unpublished, PublicSpace, PUBLISHED_PROPERTY};
use crate::backend::{BackendError, BackendErrorCode};
use crate::host::AppHandle;
use crate::library_session::LibraryDocumentPayload;

use super::pending::{self, PendingPage};
use super::sessions;

/// Largest page the editor saves.
pub(super) const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
const NO_LINK: &str = "N/A";

fn forbidden(message: &str) -> BackendError {
    BackendError::new(BackendErrorCode::Forbidden, message, false)
}

fn not_editable() -> BackendError {
    forbidden("Esa página no está en este espacio.")
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

/// Signs the Owner in to the site of `space`; returns the session token.
/// `remember` keeps the session for weeks and the username for the form.
pub(super) fn sign_in(app: &AppHandle, space: &PublicSpace, username: &str, password: &str, remember: bool) -> Result<String, BackendError> {
    let refused = || BackendError::new(BackendErrorCode::Unauthorized, "Usuario o contraseña incorrectos.", false);
    let username = username.trim();
    if username.is_empty() || password.is_empty() || username.chars().count() > 64 || password.chars().count() > 256 {
        return Err(refused());
    }
    let library = crate::library_catalog::catalog_library(app, &space.library_id)
        .ok_or_else(|| BackendError::new(BackendErrorCode::NotFound, "La biblioteca del espacio ya no está en este equipo.", false))?;
    let user_id = crate::library_users::authenticate_library_user(&library.path, username, password).ok_or_else(refused)?;
    if user_id != crate::library_users::OWNER_USER_ID {
        return Err(forbidden("Solo el Owner de la biblioteca edita la wiki."));
    }
    sessions::open(app, &space.id, &space.library_id, username, remember)
        .ok_or_else(|| BackendError::new(BackendErrorCode::Internal, "No se pudo iniciar la sesión.", true))
}

/// Whether `token` is a live Owner session of the space `space_id`.
pub(super) fn is_signed_in(app: &AppHandle, space_id: &str, token: Option<&str>) -> bool {
    sessions::is_open(app, space_id, token)
}

pub(super) fn sign_out(app: &AppHandle, token: Option<&str>) {
    sessions::close(app, token);
}

/// The Owner's sessions of spaces that are no longer published end.
pub(super) fn forget_sessions_outside(app: &AppHandle, space_ids: &[String]) {
    sessions::close_outside(app, space_ids);
}

/// The username the Owner asked to remember on the sites of this library.
pub(super) fn remembered_username(app: &AppHandle, space: &PublicSpace) -> Option<String> {
    sessions::remembered_username(app, &space.library_id)
}

// ---------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------

fn document_payload(space: &PublicSpace, path: &str) -> LibraryDocumentPayload {
    LibraryDocumentPayload {
        library_id: space.library_id.clone(),
        path: path.to_string(),
        content: None,
        expected_revision: None,
        create_if_missing: false,
        markdown_defaults: false,
        base_content: None,
    }
}

/// The source and revision of a page of the space the Owner may edit: inside
/// what it publishes and with the `#Publico` context.
fn read_page(app: &AppHandle, space: &PublicSpace, path: &str) -> Result<(String, String), BackendError> {
    if !is_editable_page(&space.items, path) {
        return Err(not_editable());
    }
    let read = crate::library_session::read_document(app, document_payload(space, path));
    let (true, Some(revision)) = (read.ok, read.revision) else {
        return Err(BackendError::new(BackendErrorCode::NotFound, read.error.unwrap_or_else(|| "La página no existe.".to_string()), false));
    };
    if !super::is_public_note(app, &space.library_id, path, &read.content) {
        return Err(forbidden("La página no tiene el contexto #Publico."));
    }
    Ok((read.content, revision))
}

/// The page as the editor opens it: its pending version when it has one
/// (`pending: true`, with that version's revision), or else its note.
fn page_document(app: &AppHandle, space: &PublicSpace, path: &str, note: String, revision: String) -> Value {
    let published = !is_unpublished(&note);
    match pending::read(app, &space.library_id, path) {
        Some(page) => json!({ "path": path, "revision": pending_revision(&page.content), "content": page.content, "pending": true, "published": published }),
        None => json!({ "path": path, "content": note, "revision": revision, "pending": false, "published": published }),
    }
}

/// `GET /api/owner/document`: the page as the editor opens it.
pub(super) fn document(app: &AppHandle, space: &PublicSpace, path: &str) -> Result<Value, BackendError> {
    let (note, revision) = read_page(app, space, path)?;
    Ok(page_document(app, space, path, note, revision))
}

/// The text of the pending version of `path`, for the Owner's preview.
pub(super) fn pending_source(app: &AppHandle, library_id: &str, path: &str) -> Option<String> {
    pending::read(app, library_id, path).map(|page| page.content)
}

fn stale() -> BackendError {
    BackendError::new(BackendErrorCode::Conflict, "La página cambió en otro lado. Volvé a abrirla para seguir.", false)
}

fn write_page(app: &AppHandle, space: &PublicSpace, path: &str, content: String, expected_revision: Option<String>, create: bool) -> Result<String, BackendError> {
    let result = crate::library_session::library_write_document(
        app.clone(),
        LibraryDocumentPayload { content: Some(content), expected_revision, create_if_missing: create, ..document_payload(space, path) },
    );
    if result.conflict.is_some() {
        return Err(BackendError::new(BackendErrorCode::Conflict, "La página cambió en otro lado. Volvé a abrirla para seguir.", false));
    }
    match (result.ok, result.revision) {
        (true, Some(revision)) => Ok(revision),
        _ => Err(BackendError::new(BackendErrorCode::Storage, result.error.unwrap_or_else(|| "No se pudo guardar la página.".to_string()), true)),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavePayload {
    pub(super) path: String,
    pub(super) content: String,
    pub(super) expected_revision: String,
}

/// `POST /api/owner/save`: the editor's save, over the revision it loaded.
/// The page keeps the `#Publico` context, or it would leave the space.
///
/// A draft is saved in its note. A published page is not: its changes go to
/// its pending version, which readers do not see until Merge. Text equal to
/// the note leaves no pending version.
pub(super) fn save(app: &AppHandle, space: &PublicSpace, payload: SavePayload) -> Result<Value, BackendError> {
    let (note, note_revision) = read_page(app, space, &payload.path)?;
    if payload.content.len() > MAX_PAGE_BYTES {
        return Err(BackendError::invalid_input("La página es demasiado grande."));
    }
    if !super::is_public_note(app, &space.library_id, &payload.path, &payload.content) {
        return Err(BackendError::invalid_input("La página tiene que conservar el contexto #Publico para seguir en la wiki."));
    }
    let stored = pending::read(app, &space.library_id, &payload.path);
    let base_revision = match &stored {
        Some(page) if pending_revision(&page.content) != payload.expected_revision => return Err(stale()),
        Some(page) => page.base_revision.clone(),
        None if is_unpublished(&note) => {
            let revision = write_page(app, space, &payload.path, payload.content, Some(payload.expected_revision), false)?;
            super::forget_snapshots(app, &space.library_id);
            return Ok(json!({ "revision": revision, "pending": false }));
        }
        None if payload.expected_revision != note_revision => return Err(stale()),
        None => note_revision.clone(),
    };
    if payload.content == note {
        pending::remove(app, &space.library_id, &payload.path)?;
        return Ok(json!({ "revision": note_revision, "pending": false }));
    }
    let revision = pending_revision(&payload.content);
    pending::write(app, &PendingPage { library_id: space.library_id.clone(), path: payload.path, base_revision, content: payload.content })?;
    Ok(json!({ "revision": revision, "pending": true }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MergePayload {
    path: String,
    /// Replaces the note even if it changed after the first pending change.
    #[serde(default)]
    force: bool,
}

/// `POST /api/owner/merge`: the pending version becomes the page readers
/// see. If the note changed in Notia after the first pending change, it
/// asks first (a conflict) unless `force`. The reading-order links the
/// version changed are applied to the pages around it now; one that would
/// close a cycle keeps its published value.
pub(super) fn merge(app: &AppHandle, space: &PublicSpace, payload: MergePayload) -> Result<Value, BackendError> {
    let (note, revision) = read_page(app, space, &payload.path)?;
    let page = pending::read(app, &space.library_id, &payload.path)
        .ok_or_else(|| BackendError::invalid_input("Esta página no tiene cambios sin publicar."))?;
    if page.base_revision != revision && !payload.force {
        return Err(BackendError::new(
            BackendErrorCode::Conflict,
            "La página cambió en Notia después de que empezaste a editarla en la wiki. Merge la reemplaza con tu versión.",
            false,
        ));
    }
    if !super::is_public_note(app, &space.library_id, &payload.path, &page.content) {
        return Err(BackendError::invalid_input("La página tiene que conservar el contexto #Publico para seguir en la wiki."));
    }
    let links = changed_links(&note, &page.content, &payload.path);
    let mut content = page.content;
    let mut revision = write_page(app, space, &payload.path, content.clone(), Some(revision), false)?;
    pending::remove(app, &space.library_id, &payload.path)?;
    let mut problems = Vec::new();
    for (key, old_value, new_value) in links {
        match sync_link(app, space, &payload.path, key, &old_value, &new_value) {
            Ok(None) => {}
            Ok(Some(problem)) => {
                // The link stays as readers had it.
                if let Some(restored) = with_property(&content, key, &old_value) {
                    revision = write_page(app, space, &payload.path, restored.clone(), Some(revision), false)?;
                    content = restored;
                }
                problems.push(problem);
            }
            Err(error) => problems.push(error.message),
        }
    }
    refresh(app, space);
    Ok(json!({
        "path": payload.path,
        "content": content,
        "revision": revision,
        "pending": false,
        "warning": (!problems.is_empty()).then(|| problems.join(" ")),
    }))
}

/// Applies a changed `nextPage`/`previousPage` of `path` to the page it
/// pointed to and the one it points to now; a problem comes back as text.
fn sync_link(app: &AppHandle, space: &PublicSpace, path: &str, key: &str, old_value: &str, new_value: &str) -> Result<Option<String>, BackendError> {
    let payload = json!({ "libraryId": space.library_id, "logicalPath": path, "key": key, "oldValue": old_value, "newValue": new_value });
    let payload: crate::page_links::PageLinkPayload =
        serde_json::from_value(payload).map_err(|_| BackendError::invalid_input("El enlace de página no es válido."))?;
    let opposite = if key == "nextPage" { "previousPage" } else { "nextPage" };
    let targets: Vec<(String, Option<String>)> = [old_value, new_value]
        .into_iter()
        .filter_map(|value| extract_link_path(value).and_then(|reference| resolve_link_path(&reference, path)))
        .map(|target| {
            let before = note_state(app, space, &target).map(|(_, revision)| revision);
            (target, before)
        })
        .collect();
    let result = crate::page_links::sync_page_link(app, payload)?;
    for (target, before) in targets {
        follow_note(app, space, &target, opposite, before)?;
    }
    Ok(result.error)
}

/// The note at `path` and its revision, as the library has them.
fn note_state(app: &AppHandle, space: &PublicSpace, path: &str) -> Option<(String, String)> {
    let read = crate::library_session::read_document(app, document_payload(space, path));
    match (read.ok, read.revision) {
        (true, Some(revision)) => Some((read.content, revision)),
        _ => None,
    }
}

/// After the wiki set `key` of the note at `path` (reading order,
/// publication), its pending version gets the same value, so a Merge does
/// not undo it. If the note had revision `before` when the pending version
/// was based on it, it is now based on the new one: the wiki's own change
/// is not an edit made in Notia.
fn follow_note(app: &AppHandle, space: &PublicSpace, path: &str, key: &str, before: Option<String>) -> Result<(), BackendError> {
    if pending::read(app, &space.library_id, path).is_none() {
        return Ok(());
    }
    let Some((note, after)) = note_state(app, space, path) else {
        return Ok(());
    };
    let Some(value) = crate::backend::page_links::frontmatter_value(&note, key) else {
        return Ok(());
    };
    pending::follow_property(app, &space.library_id, path, key, &value, before.map(|before| (before, after)))
}

/// Runs `change`, which sets `key` of the note at `path`, and then
/// `follow_note`.
fn follow_change<T>(app: &AppHandle, space: &PublicSpace, path: &str, key: &str, change: impl FnOnce() -> Result<T, BackendError>) -> Result<T, BackendError> {
    if pending::read(app, &space.library_id, path).is_none() {
        return change();
    }
    let before = note_state(app, space, path).map(|(_, revision)| revision);
    let result = change()?;
    follow_note(app, space, path, key, before)?;
    Ok(result)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PagePayload {
    path: String,
}

/// `POST /api/owner/discard`: forgets the pending version; returns the page
/// as readers see it, for the editor to open it again.
pub(super) fn discard(app: &AppHandle, space: &PublicSpace, payload: PagePayload) -> Result<Value, BackendError> {
    let (note, revision) = read_page(app, space, &payload.path)?;
    pending::remove(app, &space.library_id, &payload.path)?;
    Ok(page_document(app, space, &payload.path, note, revision))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PublishPayload {
    path: String,
    published: bool,
}

/// `POST /api/owner/publish`: shows the page to readers or hides it again.
/// Returns the page as it is now, for the editor to open it again.
pub(super) fn publish(app: &AppHandle, space: &PublicSpace, payload: PublishPayload) -> Result<Value, BackendError> {
    let (content, revision) = read_page(app, space, &payload.path)?;
    let value = if payload.published { "true" } else { "false" };
    let (content, revision) = match with_property(&content, PUBLISHED_PROPERTY, value) {
        Some(changed) => {
            // Pending changes stay pending, with the new state.
            let revision = follow_change(app, space, &payload.path, PUBLISHED_PROPERTY, || {
                write_page(app, space, &payload.path, changed.clone(), Some(revision), false)
            })?;
            (changed, revision)
        }
        None if is_unpublished(&content) == !payload.published => (content, revision),
        None => return Err(BackendError::invalid_input("Las propiedades de la página no se pueden leer: revisá su frontmatter.")),
    };
    super::forget_snapshots(app, &space.library_id);
    let mut view = page_document(app, space, &payload.path, content, revision);
    view["draft"] = json!(!payload.published);
    Ok(view)
}

// ---------------------------------------------------------------------------
// Reading order
// ---------------------------------------------------------------------------

/// Sets `key` of the note at `path` to point to `target` (`N/A` without
/// one), and of its pending version if it has one. A note that is not
/// there is left alone.
fn set_link(app: &AppHandle, space: &PublicSpace, documents: &crate::library_documents::Documents<'_>, path: &str, key: &str, target: Option<&str>) -> Result<(), BackendError> {
    let Some(source) = documents.read(path)? else {
        return Ok(());
    };
    let value = target.map_or_else(|| NO_LINK.to_string(), page_link);
    match with_property(&source, key, &value) {
        Some(changed) => follow_change(app, space, path, key, || documents.write(path, Some(&source), &changed)),
        None => Ok(()),
    }
}

fn points_to(documents: &crate::library_documents::Documents<'_>, path: &str, key: &str, target: &str) -> Result<bool, BackendError> {
    Ok(documents
        .read(path)?
        .and_then(|source| linked_page(&source, path, key))
        .is_some_and(|linked| linked.eq_ignore_ascii_case(target)))
}

/// Puts `page` right after `after` in the reading order: between it and the
/// page that followed it.
fn link_after(app: &AppHandle, space: &PublicSpace, after: &str, page: &str) -> Result<(), BackendError> {
    crate::library_documents::with_documents(app, &space.library_id, |documents| {
        let source = documents.read(after)?.ok_or_else(not_editable)?;
        let following = linked_page(&source, after, "nextPage").filter(|next| !next.eq_ignore_ascii_case(page));
        set_link(app, space, documents, after, "nextPage", Some(page))?;
        set_link(app, space, documents, page, "previousPage", Some(after))?;
        set_link(app, space, documents, page, "nextPage", following.as_deref())?;
        if let Some(following) = following.as_deref() {
            if points_to(documents, following, "previousPage", after)? {
                set_link(app, space, documents, following, "previousPage", Some(page))?;
            }
        }
        Ok(())
    })
}

/// Joins the pages before and after `page` before it goes.
fn unlink(app: &AppHandle, space: &PublicSpace, page: &str, source: &str) -> Result<(), BackendError> {
    let previous = linked_page(source, page, "previousPage");
    let next = linked_page(source, page, "nextPage");
    crate::library_documents::with_documents(app, &space.library_id, |documents| {
        if let Some(previous) = previous.as_deref() {
            if points_to(documents, previous, "nextPage", page)? {
                set_link(app, space, documents, previous, "nextPage", next.as_deref())?;
            }
        }
        if let Some(next) = next.as_deref() {
            if points_to(documents, next, "previousPage", page)? {
                set_link(app, space, documents, next, "previousPage", previous.as_deref())?;
            }
        }
        Ok(())
    })
}

/// Sets `previousPage` and `nextPage` of every page of `order` so the
/// reading order is exactly `order`. Only the links that differ are
/// written; at the ends, a link to a note outside the space stays, as the
/// index skips it anyway, unless the note is one of `gone` (being deleted).
fn relink(app: &AppHandle, space: &PublicSpace, order: &[String], gone: &[String]) -> Result<(), BackendError> {
    let in_space = |path: &str| order.iter().chain(gone).any(|page| page.eq_ignore_ascii_case(path));
    crate::library_documents::with_documents(app, &space.library_id, |documents| {
        for (path, previous, next) in chain_links(order) {
            let Some(source) = documents.read(path)? else {
                continue;
            };
            for (key, wanted) in [("previousPage", previous), ("nextPage", next)] {
                let current = linked_page(&source, path, key);
                let keep = match (current.as_deref(), wanted) {
                    (Some(current), Some(wanted)) => current.eq_ignore_ascii_case(wanted),
                    (Some(current), None) => !in_space(current),
                    (None, None) => true,
                    (None, Some(_)) => false,
                };
                if !keep {
                    set_link(app, space, documents, path, key, wanted)?;
                }
            }
        }
        Ok(())
    })
}

/// Moves the page at `path` into `folder` of the space; returns its new
/// path. Its pending version goes with it. A folder that forces another
/// context would take it out of the space: it goes back and the move fails.
fn relocate(app: &AppHandle, space: &PublicSpace, path: &str, folder: &str) -> Result<String, BackendError> {
    if !is_creatable_folder(&space.items, folder) {
        return Err(forbidden("Esa carpeta no está en este espacio."));
    }
    let planned = notia_backend_core::library_tools::plan_entry_move(path, folder)?;
    let destination = planned.destination.as_str().to_string();
    if !is_editable_page(&space.items, &destination) {
        return Err(not_editable());
    }
    if exists(app, &space.library_id, &destination)? {
        return Err(BackendError::new(BackendErrorCode::Conflict, "Ya hay una página con ese nombre en esa carpeta.", false));
    }
    let before = note_state(app, space, path).map(|(_, revision)| revision);
    crate::library_session::move_entry(app, &space.library_id, &planned)?;
    let moved = crate::library_session::read_library_text(app, &space.library_id, &destination)?;
    if !super::is_public_note(app, &space.library_id, &destination, &moved) {
        if let Ok(back) = notia_backend_core::library_tools::plan_entry_move(&destination, parent_folder(path)) {
            let _ = crate::library_session::move_entry(app, &space.library_id, &back);
        }
        return Err(forbidden("Esa carpeta tiene un contexto distinto de #Publico."));
    }
    if let Some(mut page) = pending::read(app, &space.library_id, path) {
        // Moving is not an edit made in Notia: Merge does not ask for it.
        let after = note_state(app, space, &destination).map(|(_, revision)| revision);
        if let (Some(before), Some(after)) = (before, after) {
            if page.base_revision == before {
                page.base_revision = after;
            }
        }
        page.path = destination.clone();
        pending::write(app, &page)?;
        pending::remove(app, &space.library_id, path)?;
    }
    Ok(destination)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MovePayload {
    path: String,
    /// `before` or `after` a `page`; `before` or `inside` a `folder`.
    placement: String,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    folder: Option<String>,
}

impl MovePayload {
    fn target(&self) -> Result<DropTarget, BackendError> {
        let folder = self.folder.as_deref().map(|folder| folder.trim().trim_matches('/').to_string());
        match (self.placement.as_str(), self.page.clone(), folder) {
            ("before", Some(page), None) => Ok(DropTarget::BeforePage(page)),
            ("after", Some(page), None) => Ok(DropTarget::AfterPage(page)),
            ("before", None, Some(folder)) => Ok(DropTarget::BeforeFolder(folder)),
            ("after", None, Some(folder)) => Ok(DropTarget::AfterFolder(folder)),
            ("inside", None, Some(folder)) => Ok(DropTarget::Inside(folder)),
            _ => Err(BackendError::invalid_input("No se entiende adónde va la página.")),
        }
    }
}

/// `POST /api/owner/move`: the Owner dragged a page in the index. It goes
/// to the folder of where it was dropped, and `previousPage`/`nextPage`
/// of the pages are set so the reading order is the one the index shows
/// with the page in its new place.
pub(super) fn move_page(app: &AppHandle, space: &PublicSpace, payload: MovePayload) -> Result<Value, BackendError> {
    read_page(app, space, &payload.path)?;
    let target = payload.target()?;
    if let DropTarget::BeforeFolder(folder) | DropTarget::AfterFolder(folder) | DropTarget::Inside(folder) = &target {
        if !is_creatable_folder(&space.items, folder) {
            return Err(forbidden("Esa carpeta no está en este espacio."));
        }
    }
    // The order as the library has it now, drafts included.
    super::forget_snapshots(app, &space.library_id);
    let snapshot = super::snapshot(app, &space.id)?;
    let order = snapshot.site_for(true).order().to_vec();
    let plan = plan_move(&order, &payload.path, &target).map_err(BackendError::invalid_input)?;
    let current = order.iter().find(|path| path.eq_ignore_ascii_case(&payload.path)).cloned().ok_or_else(not_editable)?;
    let path = if parent_folder(&current).eq_ignore_ascii_case(&plan.folder) { current.clone() } else { relocate(app, space, &current, &plan.folder)? };
    let order: Vec<String> = plan.order.into_iter().map(|page| if page == current { path.clone() } else { page }).collect();
    relink(app, space, &order, &[])?;
    refresh(app, space);
    Ok(json!({ "path": path, "url": page_url(&path) }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FolderMovePayload {
    /// The folder the Owner dragged.
    folder: String,
    /// `before` or `after` a `page` or a `target` folder.
    placement: String,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    target: Option<String>,
}

impl FolderMovePayload {
    fn drop_target(&self) -> Result<DropTarget, BackendError> {
        let target = self.target.as_deref().map(|folder| folder.trim().trim_matches('/').to_string());
        match (self.placement.as_str(), self.page.clone(), target) {
            ("before", Some(page), None) => Ok(DropTarget::BeforePage(page)),
            ("after", Some(page), None) => Ok(DropTarget::AfterPage(page)),
            ("before", None, Some(folder)) => Ok(DropTarget::BeforeFolder(folder)),
            ("after", None, Some(folder)) => Ok(DropTarget::AfterFolder(folder)),
            _ => Err(BackendError::invalid_input("No se entiende adónde va la carpeta.")),
        }
    }
}

/// `POST /api/owner/move-folder`: the Owner dragged a folder or a group of
/// the index among its siblings. Its pages keep their folder on disk; the
/// reading order changes so the index shows the folder in its new place.
pub(super) fn move_folder(app: &AppHandle, space: &PublicSpace, payload: FolderMovePayload) -> Result<Value, BackendError> {
    let folder = payload.folder.trim().trim_matches('/').to_string();
    // The space's own folders are not in the index: their subfolders are its groups.
    if !is_deletable_folder(&space.items, &folder) {
        return Err(forbidden("Esa carpeta no está en este espacio."));
    }
    let target = payload.drop_target()?;
    if let DropTarget::BeforeFolder(other) | DropTarget::AfterFolder(other) = &target {
        if !is_deletable_folder(&space.items, other) {
            return Err(forbidden("Esa carpeta no está en este espacio."));
        }
    }
    let group = is_space_folder(&space.items, parent_folder(&folder));
    let order = plan_folder_move(&current_order(app, space)?, &folder, &target, group).map_err(BackendError::invalid_input)?;
    relink(app, space, &order, &[])?;
    refresh(app, space);
    Ok(json!({ "ok": true }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RenamePayload {
    path: String,
    title: String,
}

/// Renames the note at `path` to `file_name` in its folder; returns its new
/// path. Its pending version goes with it, as when it moves.
fn rename_file(app: &AppHandle, space: &PublicSpace, path: &str, file_name: &str) -> Result<String, BackendError> {
    let folder = parent_folder(path);
    let destination = if folder.is_empty() { file_name.to_string() } else { format!("{folder}/{file_name}") };
    if !is_editable_page(&space.items, &destination) {
        return Err(forbidden("El espacio publica esta página por su nombre: cambiale el nombre desde Notia y desde Configuraciones → Publicar."));
    }
    if exists(app, &space.library_id, &destination)? {
        return Err(BackendError::new(BackendErrorCode::Conflict, "Ya hay una página con ese nombre en esa carpeta.", false));
    }
    let before = note_state(app, space, path).map(|(_, revision)| revision);
    let result = crate::library_session::mutate_entry_at(app, &space.library_id, "rename", path, Some(file_name), None, None, None);
    if !result.ok {
        return Err(BackendError::new(BackendErrorCode::Storage, result.error.unwrap_or_else(|| "No se pudo cambiar el nombre de la página.".to_string()), true));
    }
    if let Some(mut page) = pending::read(app, &space.library_id, path) {
        // Renaming is not an edit made in Notia: Merge does not ask for it.
        let after = note_state(app, space, &destination).map(|(_, revision)| revision);
        if let (Some(before), Some(after)) = (before, after) {
            if page.base_revision == before {
                page.base_revision = after;
            }
        }
        page.path = destination.clone();
        pending::write(app, &page)?;
        pending::remove(app, &space.library_id, path)?;
    }
    Ok(destination)
}

/// Writes `title` into the note at `path` and into its pending version, if
/// it has one, so a Merge does not bring the old title back.
fn retitle(app: &AppHandle, space: &PublicSpace, path: &str, title: &str) -> Result<(), BackendError> {
    let (note, revision) = read_page(app, space, path)?;
    let changed = with_title(&note, title);
    let written = if changed == note { revision.clone() } else { write_page(app, space, path, changed, Some(revision.clone()), false)? };
    if let Some(mut page) = pending::read(app, &space.library_id, path) {
        page.content = with_title(&page.content, title);
        if page.base_revision == revision {
            page.base_revision = written;
        }
        pending::write(app, &page)?;
    }
    Ok(())
}

/// `POST /api/owner/rename`: the page takes a new name, as a new page gets
/// one: its title (its `title` property or its first heading) and its file
/// name, so its address changes too. It applies now, like a move, without
/// waiting for Merge. The pages around it point to its new path. A name
/// that differs only in capitals keeps the file, as Windows and Android
/// would see the same one.
pub(super) fn rename(app: &AppHandle, space: &PublicSpace, payload: RenamePayload) -> Result<Value, BackendError> {
    read_page(app, space, &payload.path)?;
    let name = entry_name(&payload.title).ok_or_else(|| BackendError::invalid_input("Escribí un nombre válido."))?;
    let file_name = format!("{name}.md");
    let current_name = payload.path.rsplit('/').next().unwrap_or(&payload.path);
    let order = current_order(app, space)?;
    let path = if current_name.eq_ignore_ascii_case(&file_name) { payload.path.clone() } else { rename_file(app, space, &payload.path, &file_name)? };
    retitle(app, space, &path, &payload.title)?;
    if path != payload.path {
        let order: Vec<String> = order.into_iter().map(|page| if page.eq_ignore_ascii_case(&payload.path) { path.clone() } else { page }).collect();
        relink(app, space, &order, &[])?;
    }
    refresh(app, space);
    Ok(json!({ "path": path, "url": page_url(&path) }))
}

// ---------------------------------------------------------------------------
// New pages, groups and folders
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreatePayload {
    /// `page`, `group` (a subfolder of one of the space's folders) or
    /// `folder` (a subfolder anywhere inside them).
    pub(super) kind: String,
    /// Where it goes. For a page with `after`, that page's folder.
    pub(super) folder: String,
    pub(super) title: String,
    /// The page the new one follows in the reading order.
    #[serde(default)]
    pub(super) after: Option<String>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as u64).unwrap_or_default()
}

fn exists(app: &AppHandle, library_id: &str, path: &str) -> Result<bool, BackendError> {
    crate::library_documents::with_documents(app, library_id, |documents| Ok(documents.read(path)?.is_some()))
}

/// Whether a folder already holds files (the index has them).
fn folder_has_files(app: &AppHandle, library_id: &str, folder: &str) -> bool {
    let prefix = format!("{}/", folder.to_lowercase());
    crate::library_inventory::inventory_files(app, library_id)
        .map(|(files, _)| files.iter().any(|path| path.to_lowercase().starts_with(&prefix)))
        .unwrap_or(false)
}

fn create_page(app: &AppHandle, space: &PublicSpace, folder: &str, title: &str) -> Result<String, BackendError> {
    let name = entry_name(title).ok_or_else(|| BackendError::invalid_input("Escribí un nombre válido."))?;
    let path = format!("{folder}/{name}.md");
    if !is_editable_page(&space.items, &path) {
        return Err(not_editable());
    }
    if exists(app, &space.library_id, &path)? {
        return Err(BackendError::new(BackendErrorCode::Conflict, "Ya hay una página con ese nombre en esa carpeta.", false));
    }
    let content = new_page_source(title, now_ms());
    write_page(app, space, &path, content, None, true)?;
    // A folder that forces another context would take the page out of the
    // space: it is not created there.
    let written = crate::library_session::read_library_text(app, &space.library_id, &path)?;
    if !super::is_public_note(app, &space.library_id, &path, &written) {
        let _ = crate::library_session::mutate_entry_at(app, &space.library_id, "delete", &path, None, None, None, None);
        return Err(forbidden("Esa carpeta tiene un contexto distinto de #Publico."));
    }
    Ok(path)
}

/// `POST /api/owner/create`.
pub(super) fn create(app: &AppHandle, space: &PublicSpace, payload: CreatePayload) -> Result<Value, BackendError> {
    let folder = payload.folder.trim().trim_matches('/').to_string();
    let path = match payload.kind.as_str() {
        "page" => {
            if !is_creatable_folder(&space.items, &folder) {
                return Err(forbidden("Esa carpeta no está en este espacio."));
            }
            if let Some(after) = payload.after.as_deref() {
                read_page(app, space, after)?;
            }
            let path = create_page(app, space, &folder, &payload.title)?;
            if let Some(after) = payload.after.as_deref() {
                link_after(app, space, after, &path)?;
            }
            path
        }
        "group" | "folder" => {
            let allowed = if payload.kind == "group" { is_space_folder(&space.items, &folder) } else { is_creatable_folder(&space.items, &folder) };
            if !allowed {
                return Err(forbidden("Esa carpeta no está en este espacio."));
            }
            let name = entry_name(&payload.title).ok_or_else(|| BackendError::invalid_input("Escribí un nombre válido."))?;
            let location = format!("{folder}/{name}");
            if !is_creatable_folder(&space.items, &location) {
                return Err(BackendError::invalid_input("Escribí un nombre válido."));
            }
            if folder_has_files(app, &space.library_id, &location) {
                return Err(BackendError::new(BackendErrorCode::Conflict, "Ya hay una carpeta con ese nombre.", false));
            }
            // The index lists folders by their pages: a new one starts with one.
            create_page(app, space, &location, FIRST_PAGE_TITLE)?
        }
        _ => return Err(BackendError::invalid_input("Solo se crean páginas, grupos y carpetas.")),
    };
    refresh(app, space);
    Ok(json!({ "path": path, "url": page_url(&path) }))
}

/// The reading order of the space as the library has it now, drafts included.
fn current_order(app: &AppHandle, space: &PublicSpace) -> Result<Vec<String>, BackendError> {
    super::forget_snapshots(app, &space.library_id);
    Ok(super::snapshot(app, &space.id)?.site_for(true).order().to_vec())
}

/// The URL of the page to show once `gone` leaves `order`, if one is left.
fn url_after_removal(order: &[String], gone: impl Fn(&str) -> bool) -> Option<String> {
    page_after_removal(order, gone).map(page_url)
}

/// `POST /api/owner/delete`: the page goes, and the pages around it are
/// joined in the reading order. `url` is the page to show instead.
pub(super) fn delete(app: &AppHandle, space: &PublicSpace, payload: PagePayload) -> Result<Value, BackendError> {
    let (source, _) = read_page(app, space, &payload.path)?;
    let after = url_after_removal(&current_order(app, space)?, |page| page.eq_ignore_ascii_case(&payload.path));
    unlink(app, space, &payload.path, &source)?;
    let result = crate::library_session::mutate_entry_at(app, &space.library_id, "delete", &payload.path, None, None, None, None);
    if !result.ok {
        return Err(BackendError::new(BackendErrorCode::Storage, result.error.unwrap_or_else(|| "No se pudo eliminar la página.".to_string()), true));
    }
    pending::remove(app, &space.library_id, &payload.path)?;
    refresh(app, space);
    Ok(json!({ "ok": true, "url": after }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FolderPayload {
    folder: String,
}

/// `POST /api/owner/delete-folder`: a folder of the space goes with all it
/// holds (pages, subfolders, images). The pages around it are joined in the
/// reading order. It is refused for the folders the space publishes and
/// for a folder holding notes that are not in the space, which the Owner
/// does not see from the site. `url` is the page to show instead.
pub(super) fn delete_folder(app: &AppHandle, space: &PublicSpace, payload: FolderPayload) -> Result<Value, BackendError> {
    let folder = payload.folder.trim().trim_matches('/').to_string();
    if is_space_folder(&space.items, &folder) {
        return Err(forbidden("Esa carpeta es la que publica el espacio: se quita desde Configuraciones → Publicar."));
    }
    if !is_deletable_folder(&space.items, &folder) {
        return Err(forbidden("Esa carpeta no está en este espacio."));
    }
    // What the folder holds now, not what the index last saw.
    crate::library_inventory::reindex_library_if_changed(app, &space.library_id)?;
    let (files, _) = crate::library_inventory::inventory_files(app, &space.library_id)?;
    let inside: Vec<String> = files.into_iter().filter(|path| is_inside(path, &folder)).collect();
    if inside.is_empty() {
        return Err(BackendError::new(BackendErrorCode::NotFound, "Esa carpeta no existe o ya está vacía.", false));
    }
    let notes: Vec<&String> = inside.iter().filter(|path| path.to_lowercase().ends_with(".md")).collect();
    for note in &notes {
        let source = crate::library_session::read_library_text(app, &space.library_id, note)?;
        if !is_editable_page(&space.items, note) || !super::is_public_note(app, &space.library_id, note, &source) {
            return Err(forbidden("La carpeta tiene notas que no son de la wiki (sin el contexto #Publico). Eliminala desde Notia."));
        }
    }
    let order = current_order(app, space)?;
    let after = url_after_removal(&order, |page| is_inside(page, &folder));
    let (gone, kept): (Vec<String>, Vec<String>) = order.into_iter().partition(|page| is_inside(page, &folder));
    relink(app, space, &kept, &gone)?;
    let result = crate::library_session::mutate_entry_at(app, &space.library_id, "delete", &folder, None, None, None, None);
    if !result.ok {
        return Err(BackendError::new(BackendErrorCode::Storage, result.error.unwrap_or_else(|| "No se pudo eliminar la carpeta.".to_string()), true));
    }
    for note in &notes {
        pending::remove(app, &space.library_id, note)?;
    }
    refresh(app, space);
    Ok(json!({ "ok": true, "pages": notes.len(), "url": after }))
}

/// After a page comes or goes: the library index is read again now, so the
/// site lists it on its next request.
fn refresh(app: &AppHandle, space: &PublicSpace) {
    if let Err(error) = crate::library_inventory::reindex_library_if_changed(app, &space.library_id) {
        log::warn!("[notia:public-spaces] no se pudo reindexar la biblioteca: {}", error.message);
    }
    crate::library_graph::schedule_link_cache_rebuild(app, &space.library_id);
    super::forget_snapshots(app, &space.library_id);
}

// ---------------------------------------------------------------------------
// The editor's commands
// ---------------------------------------------------------------------------

/// Whether the editor's changes of `path` go to its pending version: it is
/// published or already has one.
fn saves_pending(app: &AppHandle, space: &PublicSpace, path: &str) -> Result<bool, BackendError> {
    if pending::read(app, &space.library_id, path).is_some() {
        return Ok(true);
    }
    let (note, _) = read_page(app, space, path)?;
    Ok(!is_unpublished(&note))
}

/// Commands the editor of the site calls (`/api/owner/invoke`): the GitBook
/// blocks of the page, its page links and the images of its SVG blocks.
/// Any other is refused.
pub(super) fn invoke(app: &AppHandle, space: &PublicSpace, command: &str, args: &Value) -> Result<Value, BackendError> {
    let payload = args.get("payload").cloned().unwrap_or(Value::Null);
    let page = |key: &str| -> Result<String, BackendError> {
        let path = payload.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        read_page(app, space, &path)?;
        Ok(path)
    };
    match command {
        // The image of an SVG block of the page: no file, no page checked.
        "markdown_svg_prepare" => {
            let payload = serde_json::from_value(payload.clone()).map_err(|_| BackendError::invalid_input("El bloque SVG pedido no es válido."))?;
            serde_json::to_value(crate::markdown_svg::markdown_svg_prepare(payload)?)
                .map_err(|_| BackendError::new(BackendErrorCode::Internal, "No se pudo preparar el SVG.", true))
        }
        "markdown_blocks_resolve" => {
            let path = page("path")?;
            let resolved = crate::gitbook_blocks::resolve_logical(app, &space.library_id, &path, &payload)?;
            serde_json::to_value(resolved).map_err(|_| BackendError::new(BackendErrorCode::Internal, "No se pudieron leer los bloques.", true))
        }
        "backend_sync_page_link" => {
            let path = page("logicalPath")?;
            if saves_pending(app, space, &path)? {
                // The pages around it change at Merge, with the rest.
                let new_value = payload.get("newValue").and_then(Value::as_str).unwrap_or_default().trim().to_string();
                let points = extract_link_path(&new_value).and_then(|reference| resolve_link_path(&reference, &path)).is_some();
                return Ok(json!({ "currentValue": if points { new_value } else { NO_LINK.to_string() }, "changed": false, "error": null }));
            }
            let mut scoped = payload.clone();
            scoped["libraryId"] = json!(space.library_id);
            scoped["logicalPath"] = json!(path);
            let payload: crate::page_links::PageLinkPayload =
                serde_json::from_value(scoped).map_err(|_| BackendError::invalid_input("El enlace de página no es válido."))?;
            let result = crate::page_links::sync_page_link(app, payload)?;
            super::forget_snapshots(app, &space.library_id);
            serde_json::to_value(result).map_err(|_| BackendError::new(BackendErrorCode::Internal, "No se pudo sincronizar el enlace.", true))
        }
        _ => Err(BackendError::new(BackendErrorCode::Unsupported, "La wiki no ofrece esa operación.", false)),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::host::{AppPaths, HostPorts, Manager};
    use crate::library_catalog::{backend_add_library, CatalogLibrary};
    use crate::library_registry::LibraryBindingRegistry;
    use crate::mobile_directory_picker::AndroidDirectoryPickerState;

    const PASSWORD: &str = "clave-del-owner";

    fn note(body: &str) -> String {
        format!("---\ncontexto: \"#Publico\"\n{body}")
    }

    /// A library with a published folder `Wiki` (`uno` → `dos`) and the
    /// space that publishes it.
    pub(in crate::public_spaces) fn setup() -> (AppHandle, PublicSpace, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("notia-wiki-owner-{}", uuid::Uuid::new_v4()));
        let folder = root.join("gaia");
        std::fs::create_dir_all(folder.join("Wiki")).expect("folder");
        std::fs::create_dir_all(folder.join("Privado")).expect("private folder");
        std::fs::create_dir_all(folder.join(".notia")).expect("library data");
        std::fs::write(folder.join("Wiki/uno.md"), note("createdAt: 1\nnextPage: \"[[Wiki/dos.md]]\"\npreviousPage: N/A\n---\n# Uno\n")).expect("uno");
        std::fs::write(folder.join("Wiki/dos.md"), note("createdAt: 2\nnextPage: N/A\npreviousPage: \"[[Wiki/uno.md]]\"\n---\n# Dos\n")).expect("dos");
        std::fs::write(folder.join("Privado/secreto.md"), "---\ncontexto: \"#Personal\"\n---\n# Secreto\n").expect("secret");
        let app = crate::create_app(AppPaths::new(Some(root.join("data")), None), HostPorts::default());
        app.manage(AndroidDirectoryPickerState::empty());
        let path = std::fs::canonicalize(&folder).expect("root").to_string_lossy().into_owned();
        app.state::<LibraryBindingRegistry>().register_desktop_root("gaia", &folder).expect("binding");
        backend_add_library(app.clone(), CatalogLibrary { id: "gaia".into(), name: "gaia".into(), path: path.clone(), android_tree_uri: None }, app.state())
            .expect("library");
        let context = crate::library_users::LibraryDatabaseContext { library_path: path, android_directory_uri: None };
        crate::library_users::set_owner_password(&app, &context, PASSWORD).expect("owner password");
        crate::library_inventory::reindex_library(&app, "gaia").expect("index");
        let spaces = json!({ "spaces": [{ "id": "wiki", "name": "Wiki", "libraryId": "gaia", "port": 52599, "enabled": true, "items": [{ "path": "Wiki", "kind": "folder" }] }] });
        crate::device_preferences::update_section(&app, "publicSpaces", |_| Ok(spaces.clone())).expect("spaces");
        let space = super::super::space(&app, "wiki").expect("space");
        (app, space, folder)
    }

    fn reader_next(app: &AppHandle, url: &str) -> Value {
        super::super::snapshot(app, "wiki").expect("snapshot").site_for(false).page_view(url).map(|page| page["next"]["url"].clone()).unwrap_or(Value::Null)
    }

    #[test]
    fn only_the_owner_signs_in() {
        let (app, space, folder) = setup();
        assert_eq!(sign_in(&app, &space, "Owner", "otra-clave-x", false).map(|_| ()).unwrap_err().code, BackendErrorCode::Unauthorized);
        let owner_name = crate::library_users::owner_account(
            &app,
            &crate::library_users::LibraryDatabaseContext { library_path: std::fs::canonicalize(&folder).expect("root").to_string_lossy().into_owned(), android_directory_uri: None },
        )
        .expect("owner")
        .0;
        let token = sign_in(&app, &space, &owner_name, PASSWORD, false).expect("signed in");
        assert!(is_signed_in(&app, "wiki", Some(&token)));
        assert!(!is_signed_in(&app, "otro", Some(&token)));
        assert_eq!(remembered_username(&app, &space), None);
        sign_out(&app, Some(&token));
        assert!(!is_signed_in(&app, "wiki", Some(&token)));
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn a_session_outlives_notia_and_remember_keeps_the_username() {
        let (app, space, folder) = setup();
        let owner_name = crate::library_users::owner_account(
            &app,
            &crate::library_users::LibraryDatabaseContext { library_path: std::fs::canonicalize(&folder).expect("root").to_string_lossy().into_owned(), android_directory_uri: None },
        )
        .expect("owner")
        .0;
        let token = sign_in(&app, &space, &format!(" {owner_name} "), PASSWORD, true).expect("signed in");
        // Notia starts again: the session and the username are read from the file.
        super::super::sessions::forget_loaded(&app);
        assert!(is_signed_in(&app, "wiki", Some(&token)));
        assert_eq!(remembered_username(&app, &space), Some(owner_name.clone()));
        // The file keeps neither the token nor the password.
        let stored = std::fs::read_to_string(app.path().app_data_dir().expect("data").join("public-spaces/owner-sessions.json")).expect("stored");
        assert!(!stored.contains(&token) && !stored.contains(PASSWORD));
        // Signing out ends the session but keeps the username; signing in
        // without "Recordarme" forgets it.
        sign_out(&app, Some(&token));
        super::super::sessions::forget_loaded(&app);
        assert!(!is_signed_in(&app, "wiki", Some(&token)));
        assert_eq!(remembered_username(&app, &space), Some(owner_name.clone()));
        let other = sign_in(&app, &space, &owner_name, PASSWORD, false).expect("signed in");
        super::super::sessions::forget_loaded(&app);
        assert!(is_signed_in(&app, "wiki", Some(&other)));
        assert_eq!(remembered_username(&app, &space), None);
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn a_page_added_after_another_is_a_draft_until_published() {
        let (app, space, folder) = setup();
        let created = create(&app, &space, CreatePayload { kind: "page".into(), folder: "Wiki".into(), title: "Nueva: parte".into(), after: Some("Wiki/uno.md".into()) })
            .expect("created");
        let path = created["path"].as_str().expect("path").to_string();
        assert_eq!(path, "Wiki/Nueva- parte.md");
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("note");
        assert!(read("Wiki/uno.md").contains("nextPage: \"[[Wiki/Nueva- parte.md]]\""));
        assert!(read("Wiki/Nueva- parte.md").contains("nextPage: \"[[Wiki/dos.md]]\""));
        assert!(read("Wiki/Nueva- parte.md").contains("previousPage: \"[[Wiki/uno.md]]\""));
        assert!(read("Wiki/dos.md").contains("previousPage: \"[[Wiki/Nueva- parte.md]]\""));

        // Readers do not see the draft and go from `uno` to `dos`; the Owner does.
        assert_eq!(reader_next(&app, "/Wiki/uno"), "/Wiki/dos");
        let snapshot = super::super::snapshot(&app, "wiki").expect("snapshot");
        assert_eq!(snapshot.site_for(true).page_view("/Wiki/uno").expect("page")["next"]["url"], "/Wiki/Nueva-%20parte");

        // A draft is saved in its note, over the revision the editor has,
        // and keeps the public context.
        let opened = document(&app, &space, &path).expect("draft");
        assert_eq!(opened["pending"], false);
        assert_eq!(opened["published"], false);
        let revision = opened["revision"].as_str().expect("revision").to_string();
        let content = opened["content"].as_str().expect("content").to_string();
        let without_context = content.replace("#Publico", "#Personal");
        let refused = save(&app, &space, SavePayload { path: path.clone(), content: without_context, expected_revision: revision.clone() }).unwrap_err();
        assert_eq!(refused.code, BackendErrorCode::InvalidInput);
        let edited = format!("{content}\nTexto nuevo.\n");
        let saved = save(&app, &space, SavePayload { path: path.clone(), content: edited.clone(), expected_revision: revision.clone() }).expect("saved");
        assert_eq!(saved["pending"], false);
        assert!(read("Wiki/Nueva- parte.md").contains("Texto nuevo."));
        let stale = save(&app, &space, SavePayload { path: path.clone(), content: edited, expected_revision: revision }).unwrap_err();
        assert_eq!(stale.code, BackendErrorCode::Conflict);

        let published = publish(&app, &space, PublishPayload { path: path.clone(), published: true }).expect("published");
        assert_eq!(published["draft"], false);
        assert_eq!(reader_next(&app, "/Wiki/uno"), "/Wiki/Nueva-%20parte");

        // Deleting it joins `uno` and `dos` again.
        delete(&app, &space, PagePayload { path: path.clone() }).expect("deleted");
        assert!(!folder.join("Wiki/Nueva- parte.md").exists());
        assert!(read("Wiki/uno.md").contains("nextPage: \"[[Wiki/dos.md]]\""));
        assert!(read("Wiki/dos.md").contains("previousPage: \"[[Wiki/uno.md]]\""));
        assert_eq!(reader_next(&app, "/Wiki/uno"), "/Wiki/dos");
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    fn reader_html(app: &AppHandle, url: &str) -> String {
        super::super::snapshot(app, "wiki").expect("snapshot").site_for(false).page_view(url).expect("page")["html"].as_str().expect("html").to_string()
    }

    fn owner_html(app: &AppHandle, url: &str) -> String {
        let snapshot = super::super::snapshot(app, "wiki").expect("snapshot");
        let site = snapshot.site_for(true);
        let pending = site.page_path(url).and_then(|path| pending_source(app, "gaia", &path));
        site.page_view_with(url, pending.as_deref()).expect("page")["html"].as_str().expect("html").to_string()
    }

    fn opened(app: &AppHandle, space: &PublicSpace, path: &str) -> (String, String) {
        let page = document(app, space, path).expect("page");
        (page["content"].as_str().expect("content").to_string(), page["revision"].as_str().expect("revision").to_string())
    }

    #[test]
    fn changes_to_a_published_page_wait_for_merge() {
        let (app, space, folder) = setup();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("note");
        let published_text = read("Wiki/uno.md");
        let (content, note_revision) = opened(&app, &space, "Wiki/uno.md");
        let edited = format!("{content}\nTexto sin publicar.\n");

        // The change is kept apart: the note and readers stay as they were.
        let saved = save(&app, &space, SavePayload { path: "Wiki/uno.md".into(), content: edited.clone(), expected_revision: note_revision.clone() }).expect("saved");
        assert_eq!(saved["pending"], true);
        assert_eq!(read("Wiki/uno.md"), published_text);
        assert!(!reader_html(&app, "/Wiki/uno").contains("Texto sin publicar."));
        assert!(owner_html(&app, "/Wiki/uno").contains("Texto sin publicar."));

        // It is still there when the editor opens again (another visit, or
        // after closing Notia: it is a file of the app's data folder).
        let again = document(&app, &space, "Wiki/uno.md").expect("page");
        assert_eq!(again["pending"], true);
        assert_eq!(again["content"], edited);
        assert_eq!(again["revision"], saved["revision"]);
        assert!(std::fs::read_dir(folder.parent().expect("root").join("data/public-spaces/pending")).expect("pending folder").count() == 1);
        let stale = save(&app, &space, SavePayload { path: "Wiki/uno.md".into(), content: edited.clone(), expected_revision: note_revision.clone() }).unwrap_err();
        assert_eq!(stale.code, BackendErrorCode::Conflict);

        // Going back to the published text leaves nothing pending.
        let back = save(&app, &space, SavePayload { path: "Wiki/uno.md".into(), content: content.clone(), expected_revision: saved["revision"].as_str().expect("revision").into() })
            .expect("back");
        assert_eq!(back["pending"], false);
        assert_eq!(back["revision"], note_revision.as_str());
        assert_eq!(document(&app, &space, "Wiki/uno.md").expect("page")["pending"], false);

        // A page added after it while it has changes: the note and the
        // pending version both point to it, so the Merge does not undo it.
        let saved = save(&app, &space, SavePayload { path: "Wiki/uno.md".into(), content: edited, expected_revision: note_revision }).expect("saved");
        let added = create(&app, &space, CreatePayload { kind: "page".into(), folder: "Wiki".into(), title: "Media".into(), after: Some("Wiki/uno.md".into()) })
            .expect("created");
        assert_eq!(added["path"], "Wiki/Media.md");
        let (pending_content, pending_revision_now) = opened(&app, &space, "Wiki/uno.md");
        assert_ne!(pending_revision_now, saved["revision"].as_str().expect("revision"));
        assert!(pending_content.contains("nextPage: \"[[Wiki/Media.md]]\""));
        assert!(pending_content.contains("Texto sin publicar."));

        let merged = merge(&app, &space, MergePayload { path: "Wiki/uno.md".into(), force: false }).expect("merged");
        assert_eq!(merged["pending"], false);
        assert!(merged["warning"].is_null());
        assert!(read("Wiki/uno.md").contains("Texto sin publicar."));
        assert!(read("Wiki/uno.md").contains("nextPage: \"[[Wiki/Media.md]]\""));
        assert!(reader_html(&app, "/Wiki/uno").contains("Texto sin publicar."));
        assert_eq!(merge(&app, &space, MergePayload { path: "Wiki/uno.md".into(), force: false }).unwrap_err().code, BackendErrorCode::InvalidInput);
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn a_merge_asks_before_replacing_a_note_changed_in_notia_and_discard_forgets() {
        let (app, space, folder) = setup();
        let (content, revision) = opened(&app, &space, "Wiki/dos.md");
        save(&app, &space, SavePayload { path: "Wiki/dos.md".into(), content: format!("{content}\nDesde la wiki.\n"), expected_revision: revision }).expect("saved");
        // Someone edits the note in Notia meanwhile.
        std::fs::write(folder.join("Wiki/dos.md"), format!("{content}\nDesde Notia.\n")).expect("edited in Notia");
        let asked = merge(&app, &space, MergePayload { path: "Wiki/dos.md".into(), force: false }).unwrap_err();
        assert_eq!(asked.code, BackendErrorCode::Conflict);
        merge(&app, &space, MergePayload { path: "Wiki/dos.md".into(), force: true }).expect("replaced");
        let note = std::fs::read_to_string(folder.join("Wiki/dos.md")).expect("note");
        assert!(note.contains("Desde la wiki.") && !note.contains("Desde Notia."));

        // Unpublishing keeps the changes pending, with the new state; Discard forgets them.
        let (content, revision) = opened(&app, &space, "Wiki/uno.md");
        save(&app, &space, SavePayload { path: "Wiki/uno.md".into(), content: format!("{content}\nBorrador.\n"), expected_revision: revision }).expect("saved");
        let hidden = publish(&app, &space, PublishPayload { path: "Wiki/uno.md".into(), published: false }).expect("unpublished");
        assert_eq!(hidden["pending"], true);
        assert!(hidden["content"].as_str().expect("content").contains("publicado: false"));
        let discarded = discard(&app, &space, PagePayload { path: "Wiki/uno.md".into() }).expect("discarded");
        assert_eq!(discarded["pending"], false);
        assert!(!discarded["content"].as_str().expect("content").contains("Borrador."));
        assert!(!std::fs::read_to_string(folder.join("Wiki/uno.md")).expect("note").contains("Borrador."));
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn a_link_changed_in_a_published_page_reaches_its_neighbours_at_merge() {
        let (app, space, folder) = setup();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("note");
        std::fs::write(folder.join("Wiki/tres.md"), note("createdAt: 3\nnextPage: N/A\npreviousPage: N/A\n---\n# Tres\n")).expect("tres");
        crate::library_inventory::reindex_library(&app, "gaia").expect("index");
        let (content, revision) = opened(&app, &space, "Wiki/uno.md");
        let relinked = content.replace("nextPage: \"[[Wiki/dos.md]]\"", "nextPage: \"[[Wiki/tres.md]]\"");
        assert_ne!(relinked, content);
        // The editor's link sync waits for the Merge.
        let synced = invoke(&app, &space, "backend_sync_page_link", &json!({ "payload": { "logicalPath": "Wiki/uno.md", "key": "nextPage", "oldValue": "[[Wiki/dos.md]]", "newValue": "[[Wiki/tres.md]]" } }))
            .expect("deferred");
        assert_eq!(synced, json!({ "currentValue": "[[Wiki/tres.md]]", "changed": false, "error": null }));
        save(&app, &space, SavePayload { path: "Wiki/uno.md".into(), content: relinked, expected_revision: revision }).expect("saved");
        assert!(read("Wiki/dos.md").contains("previousPage: \"[[Wiki/uno.md]]\""));
        assert!(read("Wiki/tres.md").contains("previousPage: N/A"));

        merge(&app, &space, MergePayload { path: "Wiki/uno.md".into(), force: false }).expect("merged");
        assert!(read("Wiki/uno.md").contains("nextPage: \"[[Wiki/tres.md]]\""));
        assert!(read("Wiki/dos.md").contains("previousPage: N/A"));
        assert!(read("Wiki/tres.md").contains("previousPage: \"[[uno.md]]\""));
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn groups_and_folders_start_with_a_page_and_stay_inside_the_space() {
        let (app, space, folder) = setup();
        let group = create(&app, &space, CreatePayload { kind: "group".into(), folder: "Wiki".into(), title: "Guías".into(), after: None }).expect("group");
        assert_eq!(group["path"], "Wiki/Guías/Nueva página.md");
        let owner_view = super::super::snapshot(&app, "wiki").expect("snapshot").site_for(true).space_view();
        assert!(owner_view["groups"].as_array().expect("groups").iter().any(|group| group["title"] == "Guías" && group["folder"] == "Wiki/Guías"));
        let nested = create(&app, &space, CreatePayload { kind: "folder".into(), folder: "Wiki/Guías".into(), title: "Avanzado".into(), after: None }).expect("folder");
        assert_eq!(nested["path"], "Wiki/Guías/Avanzado/Nueva página.md");
        assert!(folder.join("Wiki/Guías/Avanzado/Nueva página.md").exists());
        let again = create(&app, &space, CreatePayload { kind: "group".into(), folder: "Wiki".into(), title: "Guías".into(), after: None }).unwrap_err();
        assert_eq!(again.code, BackendErrorCode::Conflict);
        // A group goes only in the space's own folders, and nothing outside it.
        assert_eq!(create(&app, &space, CreatePayload { kind: "group".into(), folder: "Wiki/Guías".into(), title: "X".into(), after: None }).unwrap_err().code, BackendErrorCode::Forbidden);
        assert_eq!(create(&app, &space, CreatePayload { kind: "page".into(), folder: "Privado".into(), title: "X".into(), after: None }).unwrap_err().code, BackendErrorCode::Forbidden);
        assert_eq!(document(&app, &space, "Privado/secreto.md").unwrap_err().code, BackendErrorCode::Forbidden);
        assert_eq!(document(&app, &space, "Wiki/../Privado/secreto.md").unwrap_err().code, BackendErrorCode::Forbidden);
        assert_eq!(invoke(&app, &space, "library_read_document", &json!({ "payload": { "path": "Wiki/uno.md" } })).unwrap_err().code, BackendErrorCode::Unsupported);
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    fn moved(app: &AppHandle, space: &PublicSpace, path: &str, placement: &str, page: Option<&str>, folder: Option<&str>) -> Result<String, BackendError> {
        let payload = MovePayload { path: path.into(), placement: placement.into(), page: page.map(str::to_string), folder: folder.map(str::to_string) };
        move_page(app, space, payload).map(|moved| moved["path"].as_str().expect("path").to_string())
    }

    fn owner_order(app: &AppHandle) -> Vec<String> {
        super::super::snapshot(app, "wiki").expect("snapshot").site_for(true).order().to_vec()
    }

    #[test]
    fn the_owner_index_tags_the_pages_waiting_for_merge() {
        let (app, space, folder) = setup();
        let entry = |title: &str| {
            let view = super::super::snapshot(&app, "wiki").expect("snapshot").site_for(true).space_view_with(&super::super::pending::paths(&app, "gaia"));
            view["groups"][0]["entries"].as_array().expect("entries").iter().find(|entry| entry["title"] == title).cloned().expect(title)
        };
        assert_eq!(entry("Dos")["merge"], false);
        // A change to a published page waits for Merge, and the index says so.
        let (content, revision) = opened(&app, &space, "Wiki/dos.md");
        save(&app, &space, SavePayload { path: "Wiki/dos.md".into(), content: content.replace("# Dos", "# Dos\n\nTexto nuevo"), expected_revision: revision }).expect("pending");
        assert_eq!(entry("Dos")["merge"], true);
        assert_eq!(entry("Uno")["merge"], false);
        // Another library's pending pages are not this one's.
        assert!(super::super::pending::paths(&app, "otra").is_empty());
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn a_dragged_folder_takes_its_place_among_its_siblings() {
        let (app, space, folder) = setup();
        for title in ["Guías", "Temas"] {
            create(&app, &space, CreatePayload { kind: "group".into(), folder: "Wiki".into(), title: title.into(), after: None }).expect("group");
        }
        let order = owner_order(&app);
        let first_of = |order: &[String], group: &str| order.iter().position(|path| is_inside(path, group)).expect("group page");
        assert!(first_of(&order, "Wiki/Guías") < first_of(&order, "Wiki/Temas"));
        let moved = |payload: Value| move_folder(&app, &space, serde_json::from_value(payload).expect("payload"));

        moved(json!({ "folder": "Wiki/Temas", "placement": "before", "target": "Wiki/Guías" })).expect("moved");
        let order = owner_order(&app);
        assert!(first_of(&order, "Wiki/Temas") < first_of(&order, "Wiki/Guías"));
        // The folder stays on disk; the pages keep their names.
        assert!(folder.join("Wiki/Temas/Nueva página.md").exists());
        // The loose pages stay first: a group goes only next to another group.
        assert_eq!(moved(json!({ "folder": "Wiki/Temas", "placement": "before", "page": "Wiki/uno.md" })).unwrap_err().code, BackendErrorCode::InvalidInput);
        // Only folders inside the space.
        assert_eq!(moved(json!({ "folder": "Wiki", "placement": "after", "target": "Wiki/Guías" })).unwrap_err().code, BackendErrorCode::Forbidden);
        assert_eq!(moved(json!({ "folder": "Privado", "placement": "after", "target": "Wiki/Guías" })).unwrap_err().code, BackendErrorCode::Forbidden);
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    fn renamed(app: &AppHandle, space: &PublicSpace, path: &str, title: &str) -> Result<String, BackendError> {
        rename(app, space, RenamePayload { path: path.into(), title: title.into() }).map(|renamed| renamed["path"].as_str().expect("path").to_string())
    }

    #[test]
    fn a_renamed_page_changes_title_and_file_and_keeps_its_place() {
        let (app, space, folder) = setup();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("note");

        // A published page with pending changes: both take the title, the
        // file follows the name and the page before it points to it.
        let (content, revision) = opened(&app, &space, "Wiki/dos.md");
        save(&app, &space, SavePayload { path: "Wiki/dos.md".into(), content: content.replace("# Dos", "# Dos\n\nTexto nuevo"), expected_revision: revision }).expect("pending");
        let dos = renamed(&app, &space, "Wiki/dos.md", "  Segunda   parte ").expect("renamed");
        assert_eq!(dos, "Wiki/Segunda parte.md");
        assert!(!folder.join("Wiki/dos.md").exists());
        assert!(read("Wiki/Segunda parte.md").contains("# Segunda parte\n") && !read("Wiki/Segunda parte.md").contains("Texto nuevo"));
        assert!(read("Wiki/uno.md").contains("nextPage: \"[[Wiki/Segunda parte.md]]\""));
        assert_eq!(owner_order(&app), ["Wiki/uno.md", "Wiki/Segunda parte.md"]);
        assert_eq!(reader_next(&app, "/Wiki/uno"), "/Wiki/Segunda%20parte");
        assert!(pending::read(&app, "gaia", "Wiki/dos.md").is_none());
        let pending_content = pending::read(&app, "gaia", &dos).expect("pending renamed").content;
        assert!(pending_content.contains("# Segunda parte\n\nTexto nuevo"));
        // Renaming is not an edit made in Notia: Merge does not ask.
        merge(&app, &space, MergePayload { path: dos.clone(), force: false }).expect("merged");
        assert!(read("Wiki/Segunda parte.md").contains("# Segunda parte\n\nTexto nuevo"));

        // Only capitals: the file stays and the title changes.
        assert_eq!(renamed(&app, &space, "Wiki/uno.md", "UNO").expect("capitals"), "Wiki/uno.md");
        assert!(read("Wiki/uno.md").contains("# UNO\n"));

        // A name taken in the folder, an empty one and a page outside the space.
        create(&app, &space, CreatePayload { kind: "page".into(), folder: "Wiki".into(), title: "tres".into(), after: None }).expect("tres");
        assert_eq!(renamed(&app, &space, "Wiki/tres.md", "Segunda parte").unwrap_err().code, BackendErrorCode::Conflict);
        assert!(read("Wiki/tres.md").contains("# tres\n"));
        assert_eq!(renamed(&app, &space, "Wiki/tres.md", "  ").unwrap_err().code, BackendErrorCode::InvalidInput);
        assert_eq!(renamed(&app, &space, "Privado/secreto.md", "Otro").unwrap_err().code, BackendErrorCode::Forbidden);
        assert!(folder.join("Privado/secreto.md").exists());
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn a_dragged_page_takes_its_place_and_the_reading_order_follows() {
        let (app, space, folder) = setup();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("note");
        create(&app, &space, CreatePayload { kind: "page".into(), folder: "Wiki".into(), title: "tres".into(), after: Some("Wiki/dos.md".into()) }).expect("tres");
        create(&app, &space, CreatePayload { kind: "group".into(), folder: "Wiki".into(), title: "Guías".into(), after: None }).expect("group");
        assert_eq!(owner_order(&app), ["Wiki/uno.md", "Wiki/dos.md", "Wiki/tres.md", "Wiki/Guías/Nueva página.md"]);

        // Up, in the same folder: the whole space is one chain in the new order.
        assert_eq!(moved(&app, &space, "Wiki/tres.md", "before", Some("Wiki/uno.md"), None).expect("up"), "Wiki/tres.md");
        assert_eq!(owner_order(&app), ["Wiki/tres.md", "Wiki/uno.md", "Wiki/dos.md", "Wiki/Guías/Nueva página.md"]);
        assert!(read("Wiki/tres.md").contains("previousPage: N/A") && read("Wiki/tres.md").contains("nextPage: \"[[Wiki/uno.md]]\""));
        assert!(read("Wiki/uno.md").contains("previousPage: \"[[Wiki/tres.md]]\""));
        assert!(read("Wiki/dos.md").contains("nextPage: \"[[Wiki/Guías/Nueva página.md]]\""));
        assert!(read("Wiki/Guías/Nueva página.md").contains("previousPage: \"[[Wiki/dos.md]]\""));

        // Into a folder: the note moves there, at its end.
        let uno = moved(&app, &space, "Wiki/uno.md", "inside", None, Some("Wiki/Guías")).expect("inside");
        assert_eq!(uno, "Wiki/Guías/uno.md");
        assert!(!folder.join("Wiki/uno.md").exists());
        assert_eq!(owner_order(&app), ["Wiki/tres.md", "Wiki/dos.md", "Wiki/Guías/Nueva página.md", "Wiki/Guías/uno.md"]);
        assert!(read("Wiki/tres.md").contains("nextPage: \"[[Wiki/dos.md]]\""));
        assert!(read("Wiki/Guías/uno.md").contains("previousPage: \"[[Wiki/Guías/Nueva página.md]]\"") && read("Wiki/Guías/uno.md").contains("nextPage: N/A"));
        // Readers step over the draft.
        assert_eq!(reader_next(&app, "/Wiki/dos"), "/Wiki/Gu%C3%ADas/uno");

        // A published page with pending changes takes them along, and Merge
        // does not take the move for an edit made in Notia.
        let (content, revision) = opened(&app, &space, "Wiki/dos.md");
        save(&app, &space, SavePayload { path: "Wiki/dos.md".into(), content: content.replace("# Dos", "# Dos editada"), expected_revision: revision }).expect("pending");
        let dos = moved(&app, &space, "Wiki/dos.md", "before", Some("Wiki/Guías/Nueva página.md"), None).expect("with pending");
        assert_eq!(dos, "Wiki/Guías/dos.md");
        assert!(pending::read(&app, "gaia", "Wiki/dos.md").is_none());
        let pending_content = pending::read(&app, "gaia", &dos).expect("pending moved").content;
        assert!(pending_content.contains("# Dos editada") && pending_content.contains("nextPage: \"[[Wiki/Guías/Nueva página.md]]\""));
        merge(&app, &space, MergePayload { path: dos.clone(), force: false }).expect("merged");
        assert!(read("Wiki/Guías/dos.md").contains("# Dos editada"));
        assert_eq!(owner_order(&app), ["Wiki/tres.md", "Wiki/Guías/dos.md", "Wiki/Guías/Nueva página.md", "Wiki/Guías/uno.md"]);

        // Out of the group, before it: a loose page again.
        assert_eq!(moved(&app, &space, "Wiki/Guías/uno.md", "after", Some("Wiki/tres.md"), None).expect("out"), "Wiki/uno.md");
        assert_eq!(owner_order(&app), ["Wiki/tres.md", "Wiki/uno.md", "Wiki/Guías/dos.md", "Wiki/Guías/Nueva página.md"]);

        // Nothing leaves the space, and a name taken in the folder stays.
        assert_eq!(moved(&app, &space, "Wiki/uno.md", "inside", None, Some("Privado")).unwrap_err().code, BackendErrorCode::Forbidden);
        assert_eq!(moved(&app, &space, "Privado/secreto.md", "before", Some("Wiki/uno.md"), None).unwrap_err().code, BackendErrorCode::Forbidden);
        create(&app, &space, CreatePayload { kind: "page".into(), folder: "Wiki/Guías".into(), title: "tres".into(), after: None }).expect("same name");
        assert_eq!(moved(&app, &space, "Wiki/tres.md", "inside", None, Some("Wiki/Guías")).unwrap_err().code, BackendErrorCode::Conflict);
        assert!(folder.join("Wiki/tres.md").exists());
        assert_eq!(moved(&app, &space, "Wiki/tres.md", "inside", Some("Wiki/uno.md"), None).unwrap_err().code, BackendErrorCode::InvalidInput);
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn a_folder_goes_with_all_it_holds_and_the_pages_around_it_are_joined() {
        let (app, space, folder) = setup();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("note");
        create(&app, &space, CreatePayload { kind: "group".into(), folder: "Wiki".into(), title: "Guías".into(), after: None }).expect("group");
        create(&app, &space, CreatePayload { kind: "page".into(), folder: "Wiki/Guías".into(), title: "Paso".into(), after: Some("Wiki/Guías/Nueva página.md".into()) })
            .expect("paso");
        create(&app, &space, CreatePayload { kind: "page".into(), folder: "Wiki".into(), title: "tres".into(), after: Some("Wiki/dos.md".into()) }).expect("tres");
        // One chain through the group, which comes last.
        moved(&app, &space, "Wiki/tres.md", "after", Some("Wiki/dos.md"), None).expect("chain");
        assert_eq!(owner_order(&app), ["Wiki/uno.md", "Wiki/dos.md", "Wiki/tres.md", "Wiki/Guías/Nueva página.md", "Wiki/Guías/Paso.md"]);
        assert!(read("Wiki/tres.md").contains("nextPage: \"[[Wiki/Guías/Nueva página.md]]\""));
        std::fs::write(folder.join("Wiki/Guías/foto.png"), b"png").expect("image");

        // Refused: the space's own folder, one outside it, one that does not exist.
        let refused = |name: &str| delete_folder(&app, &space, FolderPayload { folder: name.into() }).unwrap_err().code;
        assert_eq!(refused("Wiki"), BackendErrorCode::Forbidden);
        assert_eq!(refused("Privado"), BackendErrorCode::Forbidden);
        assert_eq!(refused("Wiki/Nada"), BackendErrorCode::NotFound);
        // A folder with a note that is not in the wiki stays whole.
        std::fs::create_dir_all(folder.join("Wiki/Mixta")).expect("mixed");
        std::fs::write(folder.join("Wiki/Mixta/publica.md"), note("createdAt: 9\n---\n# Pública\n")).expect("public");
        std::fs::write(folder.join("Wiki/Mixta/privada.md"), "---\ncontexto: \"#Personal\"\n---\n# Privada\n").expect("private");
        assert_eq!(refused("Wiki/Mixta"), BackendErrorCode::Forbidden);
        assert!(folder.join("Wiki/Mixta/privada.md").exists() && folder.join("Wiki/Mixta/publica.md").exists());
        std::fs::remove_dir_all(folder.join("Wiki/Mixta")).expect("clean mixed");

        let deleted = delete_folder(&app, &space, FolderPayload { folder: "/Wiki/Guías/".into() }).expect("delete folder");
        assert_eq!(deleted["pages"], 2);
        // The group was last: the page before it is shown instead.
        assert_eq!(deleted["url"], json!(page_url("Wiki/tres.md")));
        assert!(!folder.join("Wiki/Guías").exists());
        assert_eq!(owner_order(&app), ["Wiki/uno.md", "Wiki/dos.md", "Wiki/tres.md"]);
        // No link is left pointing into the folder that went.
        assert!(read("Wiki/tres.md").contains("nextPage: N/A"));

        // Deleting a page also says which page to show: the next one.
        let gone = delete(&app, &space, PagePayload { path: "Wiki/dos.md".into() }).expect("delete page");
        assert_eq!(gone["url"], json!(page_url("Wiki/tres.md")));
        assert_eq!(owner_order(&app), ["Wiki/uno.md", "Wiki/tres.md"]);
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }
}
