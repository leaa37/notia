//! The Owner's AI chat of a wiki, on its site: one chat per space, shared by
//! all its pages and kept on this computer (`public-spaces/chats/`), so it
//! outlives the tab and Notia. A turn runs in Rust as the library's Owner,
//! with the wiki's tools only (`wiki_*`) and without the agent's memory; its
//! events and questions reach the page through a stream of JSON lines, as
//! the published Task Manager's chat. The tools read and write the pages
//! with the editor's checks (`owner.rs`): a change to a published page goes
//! to its pending version until Merge. Each turn also gets the beginning
//! of the pages around the open one and the wiki's style guide, a note of
//! the library (`.agent/wikis/<space>/style.md`) the assistant keeps with
//! `wiki_save_style` so the wiki stays uniform; a new chat does not forget
//! it. The Owner may write rules for the wiki in another hidden note
//! (`rules.md` of the same folder): a turn follows them as the agent
//! follows the library's `rules.md`, which it does not read. The rules of
//! the code are in `backend-core::public_spaces::assistant`.

use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::backend::chat_history::{ChatRole, StoredChatMessage};
use crate::backend::gitbook_blocks::document_title;
use crate::backend::public_spaces::assistant::{
    self as rules, apply_edits, context_block, create_args, edit_args, edit_summary, excerpt, new_page_body, pages_around, pages_view, parse_style,
    read_args, render_style, rules_of, rules_path, saved_note, search_args, split_page, style_args, style_path, with_body, write_args, write_summary, TurnContext,
    AROUND_DISTANCE, AROUND_EXCERPT_CHARS, CREATE_TOOL, EDIT_TOOL, LIST_TOOL, MAX_KEPT_MESSAGES, READ_TOOL, SEARCH_TOOL, STYLE_TOOL, WRITE_TOOL,
};
use crate::backend::public_spaces::editing::{entry_name, is_creatable_folder, is_editable_page};
use crate::backend::public_spaces::search::{plain_text, search, SearchDocument};
use crate::backend::public_spaces::PublicSpace;
use crate::backend::{BackendError, BackendErrorCode, BackendRequestContext, MutationPreview, MutationPreviewAction, PreviewHunk};
use crate::host::{AppHandle, Manager};

use super::owner::{self, CreatePayload, SavePayload};
use super::{pending, PublicSpacesState};

/// Longest message of the Owner.
const MAX_MESSAGE_CHARS: usize = 20_000;
const POLL_INTERVAL: Duration = Duration::from_millis(500);

fn storage_error() -> BackendError {
    BackendError::new(BackendErrorCode::Storage, "No se pudo guardar el chat de la wiki.", true)
}

fn busy() -> BackendError {
    BackendError::new(BackendErrorCode::Conflict, "La IA todavía está respondiendo en esta wiki.", false)
}

// ---------------------------------------------------------------------------
// The chat of each space
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredWikiChat {
    library_id: String,
    space_id: String,
    messages: Vec<StoredChatMessage>,
}

/// The file of a space's chat: the library and the space, without telling them.
fn chat_file(app: &AppHandle, space: &PublicSpace) -> Option<PathBuf> {
    let digest = Sha256::digest(format!("{}\n{}", space.library_id, space.id).as_bytes());
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let directory = app.path().app_data_dir().ok()?.join("public-spaces").join("chats");
    Some(directory.join(format!("{name}.json")))
}

fn read_chat(app: &AppHandle, space: &PublicSpace) -> Vec<StoredChatMessage> {
    chat_file(app, space)
        .and_then(|file| std::fs::read(file).ok())
        .and_then(|bytes| serde_json::from_slice::<StoredWikiChat>(&bytes).ok())
        .filter(|chat| chat.library_id == space.library_id && chat.space_id == space.id)
        .map(|chat| chat.messages)
        .unwrap_or_default()
}

/// Keeps the chat's last messages: written aside and then moved, so a
/// closed Notia leaves the old chat or the new one, never half of it.
fn write_chat(app: &AppHandle, space: &PublicSpace, mut messages: Vec<StoredChatMessage>) -> Result<(), BackendError> {
    let target = chat_file(app, space).ok_or_else(storage_error)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|_| storage_error())?;
    }
    let excess = messages.len().saturating_sub(MAX_KEPT_MESSAGES);
    messages.drain(..excess);
    let chat = StoredWikiChat { library_id: space.library_id.clone(), space_id: space.id.clone(), messages };
    let bytes = serde_json::to_vec(&chat).map_err(|_| storage_error())?;
    let temporary = target.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(|_| storage_error())?;
    #[cfg(unix)]
    {
        // The Owner's conversation: only this account reads it.
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&temporary, &target).map_err(|_| {
        let _ = std::fs::remove_file(&temporary);
        storage_error()
    })
}

/// `GET /api/owner/assistant`: the chat of the wiki and whether it answers now.
pub(super) fn history(app: &AppHandle, space: &PublicSpace) -> Value {
    json!({ "messages": read_chat(app, space), "running": running_turn(app, &space.id).is_some() })
}

/// `POST /api/owner/assistant/clear`: a new conversation.
pub(super) fn clear(app: &AppHandle, space: &PublicSpace) -> Result<Value, BackendError> {
    if running_turn(app, &space.id).is_some() {
        return Err(busy());
    }
    if let Some(file) = chat_file(app, space) {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(storage_error()),
        }
    }
    Ok(json!({ "messages": [] }))
}

// ---------------------------------------------------------------------------
// Turns
// ---------------------------------------------------------------------------

/// The space whose chat runs the turn `request_id`.
fn space_of_turn(app: &AppHandle, request_id: &str) -> Option<String> {
    app.state::<PublicSpacesState>().assistant_turns.lock().ok()?.get(request_id).cloned()
}

/// The turn the chat of `space_id` runs now.
fn running_turn(app: &AppHandle, space_id: &str) -> Option<String> {
    let state = app.state::<PublicSpacesState>();
    let turns = state.assistant_turns.lock().ok()?;
    turns.iter().find(|(_, space)| space.as_str() == space_id).map(|(request, _)| request.clone())
}

/// Registers the turn; one at a time per wiki, so its chat keeps its order.
fn start_turn(app: &AppHandle, space_id: &str, request_id: &str) -> Result<(), BackendError> {
    let state = app.state::<PublicSpacesState>();
    let mut turns = state.assistant_turns.lock().map_err(|_| busy())?;
    if turns.contains_key(request_id) || turns.values().any(|space| space == space_id) {
        return Err(busy());
    }
    turns.insert(request_id.to_string(), space_id.to_string());
    Ok(())
}

fn end_turn(app: &AppHandle, request_id: &str) {
    if let Ok(mut turns) = app.state::<PublicSpacesState>().assistant_turns.lock() {
        turns.remove(request_id);
    }
}

fn valid_request_id(request_id: &str) -> bool {
    (1..=64).contains(&request_id.len()) && request_id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StreamRequest {
    request_id: String,
    message: String,
    /// The page the Owner has open, if any.
    #[serde(default)]
    page: Option<String>,
}

/// The guidelines of the wiki's style guide; none when it has no note yet.
fn read_style(app: &AppHandle, space: &PublicSpace) -> Result<Vec<String>, BackendError> {
    let source = crate::library_documents::with_documents(app, &space.library_id, |documents| documents.read(&style_path(&space.id)))?;
    Ok(source.as_deref().map(parse_style).unwrap_or_default())
}

/// The rules the Owner wrote for the wiki; none when its note has none.
fn read_rules(app: &AppHandle, space: &PublicSpace) -> Result<Option<String>, BackendError> {
    let source = crate::library_documents::with_documents(app, &space.library_id, |documents| documents.read(&rules_path(&space.id)))?;
    Ok(source.as_deref().and_then(rules_of))
}

/// The rules of the wiki whose chat runs the turn `request_id`, of the
/// library `library_id`: they take the place of the library's `rules.md`.
pub(crate) fn turn_rules(app: &AppHandle, library_id: &str, request_id: &str) -> Result<Option<String>, BackendError> {
    let Some(space) = space_of_turn(app, request_id).and_then(|id| super::space(app, &id)).filter(|space| space.library_id == library_id) else {
        return Ok(None);
    };
    read_rules(app, &space)
}

/// The page as the Owner edits it: its pending version when it has one.
fn edited_source(app: &AppHandle, space: &PublicSpace, path: &str, note: &str) -> String {
    owner::pending_source(app, &space.library_id, path).unwrap_or_else(|| note.to_string())
}

/// The context block of a turn: the wiki, the page the Owner has open, the
/// beginning of the pages around it and the wiki's style guide.
fn turn_context(app: &AppHandle, space: &PublicSpace, page: Option<&str>) -> Result<String, BackendError> {
    let snapshot = super::snapshot(app, &space.id)?;
    let site = snapshot.site_for(true);
    let pages = site.listed_pages();
    let open = page.and_then(|path| pages.iter().find(|listed| listed.path.eq_ignore_ascii_case(path))).map(|listed| (listed.path, listed.title));
    let order: Vec<(&str, &str)> = pages.iter().map(|listed| (listed.path, listed.title)).collect();
    let around = open
        .map(|(path, _)| pages_around(&order, path, AROUND_DISTANCE))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|near| {
            let listed = pages.iter().find(|listed| listed.path == near.path)?;
            Some((near, excerpt(&edited_source(app, space, listed.path, listed.source), AROUND_EXCERPT_CHARS)))
        })
        .collect();
    Ok(context_block(&TurnContext {
        wiki: site.name(),
        page_count: pages.len(),
        open_page: open,
        around,
        style: read_style(app, space)?,
        style_path: style_path(&space.id),
        has_rules: read_rules(app, space)?.is_some(),
        rules_path: rules_path(&space.id),
    }))
}

fn write_line<S: Write>(stream: &mut S, value: &Value) -> std::io::Result<()> {
    let mut body = serde_json::to_vec(value).unwrap_or_else(|_| b"{\"type\":\"error\",\"message\":\"No se pudo serializar el stream.\"}".to_vec());
    body.push(b'\n');
    write!(stream, "{:X}\r\n", body.len())?;
    stream.write_all(&body)?;
    stream.write_all(b"\r\n")?;
    stream.flush()
}

fn error_line(error: &BackendError) -> Value {
    json!({ "type": "error", "error": error })
}

/// Starts the turn in its own thread; the lines it sends end with `done` or `error`.
fn spawn_turn(app: &AppHandle, space: &PublicSpace, request: StreamRequest) -> Result<mpsc::Receiver<Value>, BackendError> {
    let message = request.message.trim().to_string();
    if message.is_empty() || message.chars().count() > MAX_MESSAGE_CHARS {
        return Err(BackendError::invalid_input("El mensaje está vacío o es demasiado largo."));
    }
    let context = turn_context(app, space, request.page.as_deref())?;
    let history = read_chat(app, space);
    let (sender, receiver) = mpsc::channel();
    let events = sender.clone();
    let forward: crate::ai_chat::TurnForward = Arc::new(move |name, payload| events.send(json!({ "type": "event", "name": name, "payload": payload })).is_ok());
    let turn = crate::ai_chat::WikiTurn {
        library_id: space.library_id.clone(),
        request_id: request.request_id.clone(),
        message: message.clone(),
        messages: history.clone(),
        context,
    };
    let (app, space) = (app.clone(), space.clone());
    std::thread::Builder::new()
        .name("notia-wiki-chat".into())
        .spawn(move || {
            let runtime = app.state::<crate::backend_runtime::BackendRuntimeState>();
            let config = crate::library_config::read_library_config(&app, &space.library_id).ok().flatten().unwrap_or(Value::Null);
            let outcome = runtime.configure_from_library_config(&config).and_then(|_| crate::ai_chat::run_wiki_turn(&app, turn, forward));
            // The turn is saved in the wiki's chat before the page learns it ended.
            let last = match outcome {
                Ok(outcome) => {
                    let mut messages = history;
                    messages.push(StoredChatMessage { role: ChatRole::User, content: message, attachments: Vec::new(), agent: None });
                    messages.extend(outcome.replies().iter().cloned());
                    match write_chat(&app, &space, messages) {
                        Ok(()) => json!({ "type": "done", "outcome": outcome }),
                        Err(error) => error_line(&error),
                    }
                }
                Err(error) => error_line(&error),
            };
            let _ = sender.send(last);
        })
        .map_err(|_| BackendError::new(BackendErrorCode::Internal, "No se pudo iniciar el chat de la wiki.", true))?;
    Ok(receiver)
}

/// `POST /api/owner/assistant/stream`: runs a turn and streams its events,
/// questions and end as JSON lines. A page that leaves stops the agent.
pub(super) fn serve_stream<S: Write>(stream: &mut S, app: &AppHandle, space: &PublicSpace, body: &[u8]) {
    let headers = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: application/x-ndjson; charset=utf-8\r\n",
        "Transfer-Encoding: chunked\r\n",
        "Cache-Control: no-store, no-transform\r\n",
        "X-Content-Type-Options: nosniff\r\n",
        "Connection: close\r\n\r\n"
    );
    if stream.write_all(headers.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }
    let finish = |stream: &mut S| {
        let _ = stream.write_all(b"0\r\n\r\n");
        let _ = stream.flush();
    };
    let request = match serde_json::from_slice::<StreamRequest>(body) {
        Ok(request) if valid_request_id(&request.request_id) => request,
        _ => {
            let _ = write_line(stream, &error_line(&BackendError::invalid_input("La consulta no es válida.")));
            return finish(stream);
        }
    };
    let request_id = request.request_id.clone();
    if let Err(error) = start_turn(app, &space.id, &request_id) {
        let _ = write_line(stream, &error_line(&error));
        return finish(stream);
    }
    let receiver = match spawn_turn(app, space, request) {
        Ok(receiver) => receiver,
        Err(error) => {
            end_turn(app, &request_id);
            let _ = write_line(stream, &error_line(&error));
            return finish(stream);
        }
    };
    let mut completed = false;
    loop {
        match receiver.recv_timeout(POLL_INTERVAL) {
            Ok(line) => {
                let last = matches!(line.get("type").and_then(Value::as_str), Some("done" | "error"));
                if write_line(stream, &line).is_err() {
                    break;
                }
                if last {
                    completed = true;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = write_line(stream, &error_line(&BackendError::new(BackendErrorCode::Internal, "El chat de la wiki se cortó.", true)));
                break;
            }
        }
    }
    if !completed {
        let _ = crate::ai_chat::cancel_wiki_turn(app, &request_id);
        // The turn ends in its thread; the wiki answers again once it did.
        let _ = receiver.recv_timeout(Duration::from_secs(30));
    }
    end_turn(app, &request_id);
    finish(stream);
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ControlPayload {
    request_id: String,
    #[serde(default)]
    answer: Option<crate::ai_chat::InteractionAnswer>,
}

/// `POST /api/owner/assistant/answer` and `/cancel`: only for a turn of this wiki.
pub(super) fn control(app: &AppHandle, space: &PublicSpace, payload: ControlPayload, cancel: bool) -> Result<Value, BackendError> {
    if space_of_turn(app, &payload.request_id).as_deref() != Some(space.id.as_str()) {
        return Err(BackendError::new(BackendErrorCode::Conflict, "La consulta ya terminó.", false));
    }
    match (cancel, payload.answer) {
        (true, _) => crate::ai_chat::cancel_wiki_turn(app, &payload.request_id)?,
        (false, Some(answer)) => crate::ai_chat::answer_wiki_turn(app, &payload.request_id, answer)?,
        (false, None) => return Err(BackendError::invalid_input("Falta la respuesta.")),
    }
    Ok(json!({ "ok": true }))
}

// ---------------------------------------------------------------------------
// The wiki's tools
// ---------------------------------------------------------------------------

/// The wiki of the turn that calls a tool: the one whose chat runs it, of
/// the same library, still published. Nothing else reaches these tools.
fn turn_space(app: &AppHandle, context: &BackendRequestContext) -> Result<PublicSpace, BackendError> {
    let forbidden = || BackendError::new(BackendErrorCode::Forbidden, "Las herramientas de la wiki solo se usan desde el chat de la wiki.", false);
    if !context.actor.is_library_owner() {
        return Err(forbidden());
    }
    let id = space_of_turn(app, &context.request_id).ok_or_else(forbidden)?;
    super::space(app, &id).filter(|space| space.enabled && space.library_id == context.library_id).ok_or_else(forbidden)
}

/// A page as the assistant reads and writes it: as the editor opens it.
struct OpenedPage {
    path: String,
    source: String,
    revision: String,
    pending: bool,
    published: bool,
}

impl OpenedPage {
    fn title(&self) -> String {
        document_title(&self.source, &self.path)
    }
}

fn open_page(app: &AppHandle, space: &PublicSpace, path: &str) -> Result<OpenedPage, BackendError> {
    let path = path.trim().trim_start_matches('/');
    let document = owner::document(app, space, path)?;
    let text = |key: &str| document.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let flag = |key: &str| document.get(key).and_then(Value::as_bool).unwrap_or(false);
    Ok(OpenedPage { path: text("path"), source: text("content"), revision: text("revision"), pending: flag("pending"), published: flag("published") })
}

/// Saves the page as the editor does: a draft in its note, a published page
/// in its pending version.
fn save_page(app: &AppHandle, space: &PublicSpace, page: &OpenedPage, source: String) -> Result<Value, BackendError> {
    let saved = owner::save(app, space, SavePayload { path: page.path.clone(), content: source, expected_revision: page.revision.clone() })?;
    let pending = saved.get("pending").and_then(Value::as_bool).unwrap_or(false);
    Ok(json!({ "ok": true, "changed": true, "path": page.path, "title": page.title(), "pendingChanges": pending, "note": saved_note(pending) }))
}

/// The page with its body replaced, and the confirmation of that change.
fn rewritten(app: &AppHandle, space: &PublicSpace, arguments: &Value) -> Result<(OpenedPage, String), BackendError> {
    let args = write_args(arguments)?;
    let page = open_page(app, space, &args.path)?;
    let (head, _) = split_page(&page.source);
    let source = with_body(head, &args.content);
    Ok((page, source))
}

fn edited(app: &AppHandle, space: &PublicSpace, arguments: &Value) -> Result<(OpenedPage, String, Vec<rules::AppliedEdit>), BackendError> {
    let args = edit_args(arguments)?;
    let page = open_page(app, space, &args.path)?;
    let (head, body) = split_page(&page.source);
    let (body, applied) = apply_edits(body, &args.edits)?;
    let source = with_body(head, &body);
    Ok((page, source, applied))
}

fn list(app: &AppHandle, space: &PublicSpace) -> Result<Value, BackendError> {
    let snapshot = super::snapshot(app, &space.id)?;
    let site = snapshot.site_for(true);
    Ok(pages_view(site.name(), site.roots(), &site.listed_pages(), |path| pending::read(app, &space.library_id, path).is_some()))
}

/// Reads a page and names the pages around it, so the model can read them
/// before writing it.
fn read(app: &AppHandle, space: &PublicSpace, arguments: &Value) -> Result<Value, BackendError> {
    let args = read_args(arguments)?;
    let page = open_page(app, space, &args.path)?;
    let (_, body) = split_page(&page.source);
    let snapshot = super::snapshot(app, &space.id)?;
    let order: Vec<(&str, &str)> = snapshot.site_for(true).listed_pages().iter().map(|listed| (listed.path, listed.title)).collect();
    let around: Vec<Value> =
        pages_around(&order, &page.path, 1).iter().map(|near| json!({ "position": near.position(), "path": near.path, "title": near.title })).collect();
    Ok(json!({ "path": page.path, "title": page.title(), "published": page.published, "pendingChanges": page.pending, "content": body, "around": around }))
}

/// Saves the wiki's style guide in its note, whole.
fn save_style(app: &AppHandle, space: &PublicSpace, arguments: &Value) -> Result<Value, BackendError> {
    let args = style_args(arguments)?;
    let path = style_path(&space.id);
    let content = render_style(&space.name, &args.notes);
    crate::library_documents::with_documents(app, &space.library_id, |documents| {
        let current = documents.read(&path)?;
        documents.write(&path, current.as_deref(), &content)
    })?;
    Ok(json!({
        "ok": true,
        "changed": true,
        "path": path,
        "notes": args.notes.len(),
        "note": "Guía de estilo guardada: va en el contexto de los próximos turnos, también en un chat nuevo.",
    }))
}

/// Searches the pages as the Owner edits them: drafts and pending versions too.
fn find(app: &AppHandle, space: &PublicSpace, arguments: &Value) -> Result<Value, BackendError> {
    let args = search_args(arguments)?;
    let snapshot = super::snapshot(app, &space.id)?;
    let documents: Vec<SearchDocument> = snapshot
        .site_for(true)
        .listed_pages()
        .iter()
        .map(|page| {
            let source = owner::pending_source(app, &space.library_id, page.path).unwrap_or_else(|| page.source.to_string());
            SearchDocument { path: page.path.to_string(), title: page.title.to_string(), text: plain_text(&source) }
        })
        .collect();
    let results: Vec<Value> = search(&documents, &args.query).into_iter().map(|hit| json!({ "path": hit.path, "title": hit.title, "snippet": hit.snippet })).collect();
    Ok(json!({ "query": args.query, "count": results.len(), "results": results }))
}

fn create(app: &AppHandle, space: &PublicSpace, arguments: &Value) -> Result<Value, BackendError> {
    let args = create_args(arguments)?;
    let created = owner::create(app, space, CreatePayload { kind: "page".into(), folder: args.folder, title: args.title.clone(), after: args.after })?;
    let path = created.get("path").and_then(Value::as_str).unwrap_or_default().to_string();
    if let Some(content) = &args.content {
        let page = open_page(app, space, &path)?;
        let (head, _) = split_page(&page.source);
        save_page(app, space, &page, with_body(head, &new_page_body(&args.title, content)))?;
    }
    Ok(json!({
        "ok": true,
        "changed": true,
        "path": path,
        "url": created.get("url"),
        "published": false,
        "note": "La página se creó como borrador: los lectores no la ven hasta que el Owner la publique.",
    }))
}

/// Runs a `wiki_*` tool of a turn of a wiki's chat.
pub(crate) fn execute_tool(app: &AppHandle, context: &BackendRequestContext, name: &str, arguments: &Value) -> Result<Value, BackendError> {
    let space = turn_space(app, context)?;
    match name {
        LIST_TOOL => list(app, &space),
        READ_TOOL => read(app, &space, arguments),
        SEARCH_TOOL => find(app, &space, arguments),
        EDIT_TOOL => {
            let (page, source, _) = edited(app, &space, arguments)?;
            save_page(app, &space, &page, source)
        }
        WRITE_TOOL => {
            let (page, source) = rewritten(app, &space, arguments)?;
            save_page(app, &space, &page, source)
        }
        CREATE_TOOL => create(app, &space, arguments),
        STYLE_TOOL => save_style(app, &space, arguments),
        _ => Err(BackendError::new(BackendErrorCode::Unsupported, "La wiki no tiene esa herramienta.", false)),
    }
}

fn preview_of(call_id: &str, summary: String, hunks: Vec<PreviewHunk>) -> MutationPreview {
    MutationPreview {
        operation_id: call_id.to_string(),
        summary,
        documents: Vec::new(),
        hunks,
        allowed_actions: vec![MutationPreviewAction::ApplyAll, MutationPreviewAction::Reject, MutationPreviewAction::Cancel],
    }
}

fn line_count(text: &str) -> u32 {
    text.lines().count().max(1) as u32
}

/// What the Owner checks before a change: each replacement, the whole page
/// before and after, or the new page. Input the model can fix goes back to it.
pub(crate) fn preview(app: &AppHandle, context: &BackendRequestContext, call_id: &str, name: &str, arguments: &Value) -> Result<MutationPreview, BackendError> {
    let space = turn_space(app, context)?;
    match name {
        EDIT_TOOL => {
            let (page, _, applied) = edited(app, &space, arguments)?;
            let hunks = applied
                .into_iter()
                .enumerate()
                .map(|(index, edit)| PreviewHunk {
                    id: format!("{call_id}-{index}"),
                    document_path: page.path.clone(),
                    start_line: edit.start_line,
                    end_line: edit.end_line,
                    old_text: edit.old_text,
                    new_text: edit.new_text,
                })
                .collect::<Vec<_>>();
            Ok(preview_of(call_id, edit_summary(&page.title(), hunks.len(), page.published || page.pending), hunks))
        }
        WRITE_TOOL => {
            let (page, source) = rewritten(app, &space, arguments)?;
            let (_, before) = split_page(&page.source);
            let (_, after) = split_page(&source);
            let hunk = PreviewHunk {
                id: call_id.to_string(),
                document_path: page.path.clone(),
                start_line: 1,
                end_line: line_count(before),
                old_text: before.to_string(),
                new_text: after.to_string(),
            };
            Ok(preview_of(call_id, write_summary(&page.title(), page.published || page.pending), vec![hunk]))
        }
        CREATE_TOOL => {
            let args = create_args(arguments)?;
            let name = entry_name(&args.title).ok_or_else(|| BackendError::invalid_input("Escribí un título válido."))?;
            let path = format!("{}/{name}.md", args.folder);
            if !is_creatable_folder(&space.items, &args.folder) || !is_editable_page(&space.items, &path) {
                return Err(BackendError::new(BackendErrorCode::Forbidden, "Esa carpeta no está en esta wiki. Usá una de wiki_list_pages.", false));
            }
            if let Some(after) = &args.after {
                open_page(app, &space, after)?;
            }
            let body = new_page_body(&args.title, args.content.as_deref().unwrap_or_default());
            let hunk = PreviewHunk { id: call_id.to_string(), document_path: path.clone(), start_line: 1, end_line: line_count(&body), old_text: String::new(), new_text: body };
            Ok(preview_of(call_id, format!("Crear la página «{}» en {} (como borrador)", args.title, args.folder), vec![hunk]))
        }
        _ => Err(BackendError::new(BackendErrorCode::Unsupported, "La wiki no tiene esa herramienta.", false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{BackendActor, BackendChannel, BackendScope, PersistencePolicy, OWNER_LIBRARY_USER_ID};

    fn context(request_id: &str, user: &str) -> BackendRequestContext {
        BackendRequestContext {
            request_id: request_id.into(),
            library_id: "gaia".into(),
            actor: BackendActor { library_user_id: user.into(), external_identity: None },
            channel: BackendChannel::App,
            scope: BackendScope::Wiki,
            persistence_policy: PersistencePolicy::EphemeralNoMemory,
        }
    }

    fn file(folder: &std::path::Path, path: &str) -> String {
        std::fs::read_to_string(folder.join(path)).expect("note")
    }

    #[test]
    fn the_tools_reach_only_the_wiki_of_the_running_turn() {
        let (app, _space, folder) = super::super::owner::tests::setup();
        let owner = context("turno-1", OWNER_LIBRARY_USER_ID);
        let code = |result: Result<Value, BackendError>| result.expect_err("refused").code;
        // Outside a turn of the wiki's chat, nothing.
        assert_eq!(code(execute_tool(&app, &owner, LIST_TOOL, &json!({}))), BackendErrorCode::Forbidden);
        start_turn(&app, "wiki", "turno-1").expect("turn");
        assert_eq!(start_turn(&app, "wiki", "turno-2").expect_err("one at a time").code, BackendErrorCode::Conflict);
        assert_eq!(code(execute_tool(&app, &context("turno-1", "user-otro"), LIST_TOOL, &json!({}))), BackendErrorCode::Forbidden);

        let list = execute_tool(&app, &owner, LIST_TOOL, &json!({})).expect("list");
        assert_eq!(list["pageCount"], 2);
        assert_eq!(list["pages"][0]["path"], "Wiki/uno.md");
        assert_eq!(list["folders"], json!(["Wiki"]));
        let read = execute_tool(&app, &owner, READ_TOOL, &json!({ "path": "Wiki/uno.md" })).expect("read");
        assert_eq!(read["content"], "# Uno\n");
        assert_eq!(read["published"], true);
        assert_eq!(read["around"], json!([{ "position": "siguiente", "path": "Wiki/dos.md", "title": "Dos" }]));
        assert!(execute_tool(&app, &owner, READ_TOOL, &json!({ "path": "Privado/secreto.md" })).is_err());

        // A published page keeps its note: the change waits for Merge.
        let edit = json!({ "path": "Wiki/uno.md", "edits": [{ "oldText": "# Uno\n", "newText": "# Uno\n\nHola wiki.\n" }] });
        let checked = preview(&app, &owner, "call-1", EDIT_TOOL, &edit).expect("preview");
        assert_eq!(checked.hunks.len(), 1);
        assert!(checked.summary.contains("pendiente"));
        let note = file(&folder, "Wiki/uno.md");
        let edited = execute_tool(&app, &owner, EDIT_TOOL, &edit).expect("edit");
        assert_eq!(edited["pendingChanges"], true);
        assert_eq!(file(&folder, "Wiki/uno.md"), note);
        assert!(pending::read(&app, "gaia", "Wiki/uno.md").expect("pending").content.contains("Hola wiki."));
        assert_eq!(execute_tool(&app, &owner, SEARCH_TOOL, &json!({ "query": "hola wiki" })).expect("search")["count"], 1);
        // The same text is not there twice: the model tries again.
        assert_eq!(code(execute_tool(&app, &owner, EDIT_TOOL, &json!({ "path": "Wiki/uno.md", "edits": [{ "oldText": "Chau", "newText": "x" }] }))), BackendErrorCode::InvalidInput);

        // A new page is a draft, after the one named; a draft saves its note.
        let created = execute_tool(&app, &owner, CREATE_TOOL, &json!({ "folder": "Wiki", "title": "Tres", "content": "Texto nuevo.", "after": "Wiki/dos.md" })).expect("create");
        let path = created["path"].as_str().expect("path").to_string();
        let source = file(&folder, &path);
        assert!(source.contains("publicado: false") && source.contains("# Tres\n\nTexto nuevo."), "{source}");
        assert!(file(&folder, "Wiki/dos.md").contains(&path));
        let written = execute_tool(&app, &owner, WRITE_TOOL, &json!({ "path": path, "content": "# Tres\n\nOtro texto.\n" })).expect("write");
        assert_eq!(written["pendingChanges"], false);
        let source = file(&folder, &path);
        assert!(source.contains("contexto: \"#Publico\"") && source.ends_with("# Tres\n\nOtro texto.\n"), "{source}");
        assert!(preview(&app, &owner, "call-2", CREATE_TOOL, &json!({ "folder": "Privado", "title": "X" })).is_err());

        end_turn(&app, "turno-1");
        assert_eq!(code(execute_tool(&app, &owner, LIST_TOOL, &json!({}))), BackendErrorCode::Forbidden);
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn each_turn_sees_the_pages_around_and_the_style_guide_it_keeps() {
        let (app, space, folder) = super::super::owner::tests::setup();
        std::fs::write(folder.join("Wiki/dos.md"), "---\ncontexto: \"#Publico\"\ncreatedAt: 2\nnextPage: N/A\npreviousPage: \"[[Wiki/uno.md]]\"\n---\n# Dos\n\nVos configurás la app así.\n").expect("dos");
        crate::library_inventory::reindex_library(&app, "gaia").expect("index");
        super::super::forget_snapshots(&app, "gaia");

        // Without a guide: the turn is told to make one, with the page after the open one.
        let context = turn_context(&app, &space, Some("Wiki/uno.md")).expect("context");
        assert!(context.contains("### siguiente — «Dos» (Wiki/dos.md)\n# Dos\n\nVos configurás la app así."), "{context}");
        assert!(context.contains("Todavía no hay guía"));

        // The guide is saved without asking, in a note of the library outside the wiki.
        let owner = context_of("turno-estilo");
        start_turn(&app, "wiki", "turno-estilo").expect("turn");
        let saved = execute_tool(&app, &owner, STYLE_TOOL, &json!({ "notes": ["Voseo: «vos configurás».", "Cada página empieza con un párrafo de qué se logra."] })).expect("style");
        assert_eq!(saved["path"], ".agent/wikis/wiki/style.md");
        assert!(execute_tool(&app, &owner, STYLE_TOOL, &json!({ "notes": [] })).is_err());
        end_turn(&app, "turno-estilo");
        let note = file(&folder, ".agent/wikis/wiki/style.md");
        assert!(note.starts_with("# Estilo de la wiki «Wiki»") && note.contains("- Voseo: «vos configurás».\n"), "{note}");

        // A new chat keeps it, and the Owner's corrections reach the next turn.
        clear(&app, &space).expect("new chat");
        std::fs::write(folder.join(".agent/wikis/wiki/style.md"), format!("{note}- Ejemplos en Python.\n")).expect("corrected");
        let context = turn_context(&app, &space, Some("Wiki/dos.md")).expect("context");
        assert!(context.contains("- Voseo: «vos configurás».\n") && context.contains("- Ejemplos en Python.\n"), "{context}");
        assert!(context.contains("### anterior — «Uno» (Wiki/uno.md)"));
        // The guide is not a page of the wiki.
        assert_eq!(super::super::snapshot(&app, "wiki").expect("snapshot").site_for(true).listed_pages().len(), 2);
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    #[test]
    fn the_rules_the_owner_writes_reach_the_turns_of_the_wiki_only() {
        let (app, space, folder) = super::super::owner::tests::setup();
        let opened = super::super::public_space_rules(app.clone(), super::super::OpenPayload { id: "wiki".into() }).expect("rules");
        assert_eq!((opened.library_id.as_str(), opened.path.as_str(), opened.created), ("gaia", ".agent/wikis/wiki/rules.md", true));
        assert!(!super::super::public_space_rules(app.clone(), super::super::OpenPayload { id: "wiki".into() }).expect("rules").created);
        assert!(super::super::public_space_rules(app.clone(), super::super::OpenPayload { id: "otra".into() }).is_err());
        let note = file(&folder, ".agent/wikis/wiki/rules.md");
        assert!(note.starts_with("# Reglas de la wiki «Wiki»"), "{note}");

        // What Notia wrote is not a rule yet.
        start_turn(&app, "wiki", "turno-reglas").expect("turn");
        assert_eq!(turn_rules(&app, "gaia", "turno-reglas").expect("rules"), None);
        assert!(turn_context(&app, &space, None).expect("context").contains("no tiene reglas propias"));

        std::fs::write(folder.join(".agent/wikis/wiki/rules.md"), format!("{note}- Cada página termina con ejercicios.\n")).expect("rules written");
        let rules = turn_rules(&app, "gaia", "turno-reglas").expect("rules").expect("some rules");
        assert!(rules.ends_with("- Cada página termina con ejercicios."), "{rules}");
        assert!(turn_context(&app, &space, None).expect("context").contains("tiene reglas propias"));
        // Only the turn of that wiki, of its library.
        assert_eq!(turn_rules(&app, "otra", "turno-reglas").expect("rules"), None);
        assert_eq!(turn_rules(&app, "gaia", "turno-de-otro-chat").expect("rules"), None);
        end_turn(&app, "turno-reglas");
        assert_eq!(turn_rules(&app, "gaia", "turno-reglas").expect("rules"), None);

        // The note is not a page of the wiki, nor something the Owner's editor opens.
        crate::library_inventory::reindex_library(&app, "gaia").expect("index");
        super::super::forget_snapshots(&app, "gaia");
        assert_eq!(super::super::snapshot(&app, "wiki").expect("snapshot").site_for(true).listed_pages().len(), 2);
        assert!(open_page(&app, &space, ".agent/wikis/wiki/rules.md").is_err());
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }

    fn context_of(request_id: &str) -> BackendRequestContext {
        context(request_id, OWNER_LIBRARY_USER_ID)
    }

    #[test]
    fn the_chat_of_a_wiki_is_kept_until_a_new_one() {
        let (app, space, folder) = super::super::owner::tests::setup();
        assert_eq!(history(&app, &space)["messages"], json!([]));
        let message = StoredChatMessage { role: ChatRole::User, content: "Hola".into(), attachments: Vec::new(), agent: None };
        write_chat(&app, &space, vec![message.clone(); MAX_KEPT_MESSAGES + 5]).expect("saved");
        let kept = history(&app, &space);
        assert_eq!(kept["messages"].as_array().expect("messages").len(), MAX_KEPT_MESSAGES);
        assert_eq!(kept["running"], false);
        start_turn(&app, &space.id, "turno-1").expect("turn");
        assert_eq!(clear(&app, &space).expect_err("busy").code, BackendErrorCode::Conflict);
        end_turn(&app, "turno-1");
        clear(&app, &space).expect("cleared");
        assert_eq!(history(&app, &space)["messages"], json!([]));
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }
}
