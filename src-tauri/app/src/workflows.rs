//! Workflows of a library (the rules are in `backend::workflows`): reads and
//! writes `.agent/workflows/<name>.json` by logical path (so Android sees
//! and edits them through SAF), runs them on a computer and keeps each run
//! in the library's SQLite database for a week.
//!
//! A run goes node by node: a script node with the support scripts'
//! runner (`agent_scripts::run_script`), an AI node as a turn of the
//! Owner's agent (`execute_backend_request`, like a phase of an AI task)
//! and an Image node with the image engine (`image_generation::draw`).
//! Images travel between nodes as files of the run's folder
//! (`app_data/workflow-runs/<run>/`), deleted with the run.
//!
//! A confirmation an AI node with write tools asks for goes to the channel
//! of whoever ran the workflow: the panel (`APPROVAL_EVENT`, answered with
//! `workflow_answer`), the Owner's Telegram (buttons), or the approval of
//! the AI task whose step ran it.
//!
//! Only a computer runs workflows, never Android; every device lists,
//! reads, edits and validates them. Logs say the workflow, the node and how
//! it ended, never a value that went through a wire.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::ai_task_runner::{AnswerChoice, ApprovalAnswer};
use crate::backend::agent_scripts::{AgentScript, ParameterKind, RunEnd};
use crate::backend::ai_tasks::ApprovalKind;
use crate::backend::workflows::run::{Next, NodeStep, RunMachine, RunTrigger, RunView};
use crate::backend::workflows::validate::{validate, Availability, Catalog, PortKind, Validation};
use crate::backend::workflows::views::{self, LastRun, Palette, WorkflowCard, WorkflowSummary};
use crate::backend::workflows::{self as flows, ai_node, image_node, tools, NodeKind, ToolMode, Workflow, WorkflowNodeTurn};
use crate::backend::{
    AgentRequest, BackendActor, BackendChannel, BackendError, BackendErrorCode, BackendMessage, BackendRequest, BackendRequestContext,
    BackendRequestEnvelope, BackendResponse, BackendScope, MessageRole, OperationToken, PendingInteraction, PersistencePolicy, ProtocolVersion,
    RequestControl, ResumeDecision, ResumeRequest,
};
use crate::host::{AppHandle, Emitter, Manager};
use crate::library_registry::LibraryBindingRegistry;

pub(crate) const RUN_PROGRESS_EVENT: &str = "notia://workflow-run-progress";
pub(crate) const CHANGED_EVENT: &str = "notia://workflows-changed";
/// Prefix of the Telegram buttons of a run's approval.
pub(crate) const TELEGRAM_CALLBACK_PREFIX: &str = "wfrun:";
const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
const POLL: Duration = Duration::from_millis(250);
const RUNS_LISTED: usize = 50;
const CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as i64).unwrap_or_default()
}

fn storage(error: impl std::fmt::Display) -> BackendError {
    BackendError::new(BackendErrorCode::Storage, format!("No se pudo acceder a las corridas de los workflows: {error}"), true)
}

fn not_found(name: &str) -> BackendError {
    BackendError::new(BackendErrorCode::NotFound, format!("No hay un workflow {name} en .agent/workflows."), false)
}

fn owner_only() -> BackendError {
    BackendError::new(BackendErrorCode::Forbidden, "Los workflows son solo del Owner de la biblioteca.", false)
}

/// Why this device does not run workflows, or `None` when it does.
pub(crate) fn run_unavailable(app: &AppHandle) -> Option<&'static str> {
    (!crate::agent_scripts::is_available(app)).then_some("Los workflows corren en una computadora con Notia, no en Android: acá se pueden ver y editar.")
}

fn unavailable(app: &AppHandle) -> BackendError {
    BackendError::new(BackendErrorCode::Unsupported, run_unavailable(app).unwrap_or_default(), false)
}

// ---------------------------------------------------------------------------
// The library: scripts, agents and files
// ---------------------------------------------------------------------------

struct CatalogParts {
    scripts: Vec<AgentScript>,
    agents: Vec<String>,
    images: Option<&'static str>,
}

impl CatalogParts {
    fn load(app: &AppHandle, library_id: &str) -> Self {
        // Android has no Python: it still reads the scripts' headers, by
        // logical path, so the editor shows their ports.
        let scripts = if crate::agent_scripts::is_available(app) { crate::agent_scripts::load(app, library_id).0 } else { scripts_by_path(app, library_id) };
        let agents = crate::backend_runtime::prompt_agents(app, library_id).into_iter().map(|agent| agent.file_name).collect();
        Self { scripts, agents, images: crate::image_generation::unavailable_reason(app) }
    }

    fn catalog(&self) -> Catalog<'_> {
        Catalog {
            scripts: &self.scripts,
            agents: &self.agents,
            images: self.images.map_or(Availability::Available, Availability::Unavailable),
        }
    }
}

/// The scripts read by logical path (any device).
fn scripts_by_path(app: &AppHandle, library_id: &str) -> Vec<AgentScript> {
    let prefix = crate::backend::agent_scripts::SCRIPTS_DIRECTORY;
    let paths = crate::library_documents::inventory_paths(app, library_id, prefix).unwrap_or_default();
    crate::library_documents::with_documents(app, library_id, |documents| {
        Ok(paths
            .iter()
            .filter_map(|path| path.strip_prefix(&format!("{prefix}/")))
            .filter(|file| !file.contains('/') && file.ends_with(".py"))
            .take(crate::backend::agent_scripts::MAX_SCRIPTS)
            .filter_map(|file| documents.read(&format!("{prefix}/{file}")).ok().flatten().and_then(|content| crate::backend::agent_scripts::parse_script(file, &content)))
            .collect())
    })
    .unwrap_or_default()
}

/// The workflows of the folder, by name, and the files that are not one.
fn load_all(app: &AppHandle, library_id: &str) -> Result<(Vec<Workflow>, Vec<String>), BackendError> {
    let prefix = flows::WORKFLOWS_DIRECTORY;
    let mut files = crate::library_documents::inventory_paths(app, library_id, prefix)?
        .into_iter()
        .filter_map(|path| path.strip_prefix(&format!("{prefix}/")).map(str::to_string))
        .filter(|file| !file.contains('/') && file.to_ascii_lowercase().ends_with(".json"))
        .collect::<Vec<_>>();
    files.sort();
    crate::library_documents::with_documents(app, library_id, |documents| {
        let (mut found, mut unreadable) = (Vec::new(), Vec::new());
        for file in files {
            if found.len() >= flows::MAX_WORKFLOWS {
                unreadable.push(format!("{file}: hay más de {} workflows y este quedó afuera", flows::MAX_WORKFLOWS));
                continue;
            }
            let Some(name) = flows::name_of_file(&file) else {
                unreadable.push(format!("{file}: el nombre va en minúsculas, con letras, números y _, empezando con una letra"));
                continue;
            };
            match documents.read(&format!("{prefix}/{file}"))? {
                Some(content) => match flows::parse(&content) {
                    Ok(mut workflow) => {
                        // The file's name rules over the name inside.
                        workflow.name = name;
                        found.push(workflow);
                    }
                    Err(error) => unreadable.push(format!("{file}: {}", error.message)),
                },
                None => {}
            }
        }
        Ok((found, unreadable))
    })
}

fn read_workflow(app: &AppHandle, library_id: &str, name: &str) -> Result<Option<Workflow>, BackendError> {
    let name = flows::validate_name(name)?;
    let content = crate::library_documents::with_documents(app, library_id, |documents| documents.read(&flows::workflow_path(&name)))?;
    content
        .map(|content| {
            let mut workflow = flows::parse(&content)?;
            workflow.name = name.clone();
            Ok(workflow)
        })
        .transpose()
}

/// Writes a workflow (normalized); whether it replaced one.
fn write_workflow(app: &AppHandle, library_id: &str, workflow: &Workflow) -> Result<bool, BackendError> {
    let registry = app.state::<LibraryBindingRegistry>();
    let picker = app.state::<crate::mobile_directory_picker::AndroidDirectoryPickerState>();
    crate::filesystem::commands::ensure_library_folders(registry.inner(), picker.inner(), library_id, flows::WORKFLOWS_DIRECTORY)?;
    let path = flows::workflow_path(&workflow.name);
    let replaced = crate::library_documents::with_documents(app, library_id, |documents| {
        ensure_readme(documents)?;
        let current = documents.read(&path)?;
        documents.write(&path, current.as_deref(), &flows::to_file(workflow))?;
        Ok(current.is_some())
    })?;
    log::info!("[notia:workflows] workflow {}", if replaced { "reemplazado" } else { "creado" });
    let _ = app.emit(CHANGED_EVENT, library_id);
    Ok(replaced)
}

fn delete_file(app: &AppHandle, library_id: &str, name: &str) -> Result<(), BackendError> {
    let name = flows::validate_name(name)?;
    crate::library_documents::with_documents(app, library_id, |documents| {
        let locator = documents.locator(&flows::workflow_path(&name))?;
        if !documents.adapter.exists_locator(&locator)? {
            return Err(not_found(&name));
        }
        documents.adapter.delete_locator(&locator)
    })?;
    log::info!("[notia:workflows] workflow borrado");
    let _ = app.emit(CHANGED_EVENT, library_id);
    Ok(())
}

/// Keeps the folder's guide as Notia ships it (`#System`). Whether it was
/// missing.
pub(crate) fn ensure_readme(documents: &crate::library_documents::Documents<'_>) -> Result<bool, BackendError> {
    let current = documents.read(flows::README_PATH)?;
    documents.write(flows::README_PATH, current.as_deref(), &crate::backend::agent_workspace::with_system_context(flows::README))?;
    Ok(current.is_none())
}

fn summaries(app: &AppHandle, library_id: &str) -> (Vec<WorkflowSummary>, Vec<String>) {
    let parts = CatalogParts::load(app, library_id);
    let (workflows, unreadable) = load_all(app, library_id).unwrap_or_default();
    let catalog = parts.catalog();
    (workflows.iter().map(|workflow| views::summary(workflow, &validate(workflow, &catalog))).collect(), unreadable)
}

// ---------------------------------------------------------------------------
// Stored runs
// ---------------------------------------------------------------------------

fn write_db<T>(app: &AppHandle, library_id: &str, work: impl FnOnce(&Connection) -> Result<T, BackendError>) -> Result<T, BackendError> {
    let database = crate::ai_task_runner::database(app, library_id)?;
    let mut connection = crate::ai_task_runner::open(app, &database)?;
    connection.busy_timeout(BUSY_TIMEOUT).map_err(storage)?;
    let transaction = connection.transaction().map_err(storage)?;
    let value = work(&transaction)?;
    transaction.commit().map_err(storage)?;
    Ok(value)
}

fn store_run(app: &AppHandle, library_id: &str, view: &RunView) -> Result<(), BackendError> {
    let text = serde_json::to_string(view).map_err(storage)?;
    write_db(app, library_id, |connection| {
        connection
            .execute(
                "INSERT INTO workflow_runs (id, workflow, status, trigger, started_at, finished_at, run_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET status=excluded.status, finished_at=excluded.finished_at, run_json=excluded.run_json",
                params![view.id, view.workflow, view.status.id(), view.trigger.id(), view.started_ms, view.finished_ms, text],
            )
            .map_err(storage)?;
        Ok(())
    })
}

fn load_runs(app: &AppHandle, library_id: &str, workflow: Option<&str>) -> Result<Vec<RunView>, BackendError> {
    let now = now_ms();
    write_db(app, library_id, |connection| {
        delete_expired(connection, now)?;
        let mut statement = connection
            .prepare("SELECT run_json FROM workflow_runs WHERE (?1 IS NULL OR workflow = ?1) ORDER BY started_at DESC LIMIT ?2")
            .map_err(storage)?;
        let texts = statement
            .query_map(params![workflow, RUNS_LISTED as i64], |row| row.get::<_, String>(0))
            .map_err(storage)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage)?;
        Ok(texts.iter().filter_map(|text| serde_json::from_str(text).ok()).collect())
    })
}

fn load_run(app: &AppHandle, library_id: &str, run_id: &str) -> Result<Option<RunView>, BackendError> {
    write_db(app, library_id, |connection| {
        connection
            .query_row("SELECT run_json FROM workflow_runs WHERE id=?1", [run_id], |row| row.get::<_, String>(0))
            .optional()
            .map_err(storage)
            .map(|text| text.and_then(|text| serde_json::from_str(&text).ok()))
    })
}

/// Deletes the runs older than a week, and their folders; a live run stays.
fn delete_expired(connection: &Connection, now: i64) -> Result<usize, BackendError> {
    let live = live().lock().map(|runs| runs.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    let mut statement = connection.prepare("SELECT id FROM workflow_runs WHERE started_at < ?1").map_err(storage)?;
    let expired = statement.query_map([now - RETENTION_MS], |row| row.get::<_, String>(0)).map_err(storage)?.collect::<Result<Vec<_>, _>>().map_err(storage)?;
    let mut deleted = 0;
    for id in expired.iter().filter(|id| !live.contains(id)) {
        deleted += connection.execute("DELETE FROM workflow_runs WHERE id=?1", [id]).map_err(storage)?;
        if let Some(folder) = RUNS_FOLDER.get().map(|root| root.join(id)) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
    Ok(deleted)
}

/// `app_data/workflow-runs`, known once the plugin starts.
static RUNS_FOLDER: OnceLock<PathBuf> = OnceLock::new();

fn run_folder(app: &AppHandle, run_id: &str) -> Result<PathBuf, BackendError> {
    let root = match RUNS_FOLDER.get() {
        Some(root) => root.clone(),
        None => {
            let root = app.path().app_data_dir().map_err(|_| storage("no hay carpeta de datos"))?.join("workflow-runs");
            let _ = RUNS_FOLDER.set(root.clone());
            root
        }
    };
    let folder = root.join(run_id);
    std::fs::create_dir_all(&folder).map_err(|_| storage("no se pudo preparar la carpeta de la corrida"))?;
    Ok(folder)
}

fn image_path(folder: &Path, id: &str) -> Option<PathBuf> {
    image_node::is_valid_image_id(id).then(|| folder.join(format!("{id}.png")))
}

// ---------------------------------------------------------------------------
// Live runs and their approvals
// ---------------------------------------------------------------------------

/// Where the confirmations an AI node asks for go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApprovalChannel {
    /// The app: the panel and the banner of the window.
    Panel,
    /// The Owner's Telegram chat.
    Telegram { chat_id: i64 },
    /// The approval of the AI task whose step runs the workflow.
    AiTask { task_id: String },
}

struct PendingApproval {
    id: String,
    node: String,
    kind: ApprovalKind,
    title: String,
    detail: String,
    options: Vec<String>,
    telegram: Option<(i64, i64)>,
    sender: mpsc::Sender<ApprovalAnswer>,
}

/// An approval as the window shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApprovalView {
    pub id: String,
    pub node: String,
    pub kind: ApprovalKind,
    pub title: String,
    pub detail: String,
    pub options: Vec<String>,
    /// It waits in the app: run from the app, or its Telegram message could
    /// not be sent.
    pub in_app: bool,
}

struct LiveRun {
    library_id: String,
    view: RunView,
    control: RequestControl,
    approval: Option<PendingApproval>,
    approvals: ApprovalChannel,
}

/// Who ran a live run and where its confirmations go: a workflow its AI
/// node runs asks in the same place.
pub(crate) fn source_of_run(run_id: &str) -> Option<(RunTrigger, ApprovalChannel)> {
    live().lock().ok()?.get(run_id).map(|run| (run.view.trigger, run.approvals.clone()))
}

fn live() -> &'static Mutex<HashMap<String, LiveRun>> {
    static LIVE: OnceLock<Mutex<HashMap<String, LiveRun>>> = OnceLock::new();
    LIVE.get_or_init(Default::default)
}

fn approval_view(approval: &PendingApproval) -> ApprovalView {
    ApprovalView {
        id: approval.id.clone(),
        node: approval.node.clone(),
        kind: approval.kind,
        title: approval.title.clone(),
        detail: approval.detail.clone(),
        options: approval.options.clone(),
        in_app: approval.telegram.is_none(),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunProgress {
    pub library_id: String,
    pub run: RunView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalView>,
}

fn publish(app: &AppHandle, run_id: &str) {
    let progress = live().lock().ok().and_then(|runs| {
        runs.get(run_id).map(|run| RunProgress { library_id: run.library_id.clone(), run: run.view.clone(), approval: run.approval.as_ref().map(approval_view) })
    });
    if let Some(progress) = progress {
        let _ = app.emit(RUN_PROGRESS_EVENT, &progress);
    }
}

fn update_live(run_id: &str, view: &RunView) {
    if let Ok(mut runs) = live().lock() {
        if let Some(run) = runs.get_mut(run_id) {
            run.view = view.clone();
        }
    }
}

/// A Telegram button of a run's approval tapped by the Owner.
pub(crate) fn answer_from_telegram(data: &str) {
    let Some(rest) = data.strip_prefix(TELEGRAM_CALLBACK_PREFIX) else { return };
    let Some((approval_id, choice)) = rest.split_once(':') else { return };
    let answer = match choice {
        "c" => ApprovalAnswer { choice: AnswerChoice::Confirm, text: None, option_index: None },
        "a" => ApprovalAnswer { choice: AnswerChoice::ConfirmAll, text: None, option_index: None },
        "x" => ApprovalAnswer { choice: AnswerChoice::Cancel, text: None, option_index: None },
        option => match option.strip_prefix('o').and_then(|index| index.parse::<usize>().ok()) {
            Some(index) => ApprovalAnswer { choice: AnswerChoice::Answer, text: None, option_index: Some(index) },
            None => return,
        },
    };
    send_answer(|approval| approval.id == approval_id, answer);
}

/// A text the Owner wrote as a reply to a run's approval: it answers a
/// question or proposes something else. Whether it was one.
pub(crate) fn answer_reply_from_telegram(chat_id: i64, reply_to_message_id: i64, text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    let Ok(runs) = live().lock() else { return false };
    let Some(approval) = runs.values().filter_map(|run| run.approval.as_ref()).find(|approval| approval.telegram == Some((chat_id, reply_to_message_id))) else {
        return false;
    };
    let choice = if approval.kind == ApprovalKind::Clarification { AnswerChoice::Answer } else { AnswerChoice::Propose };
    approval.sender.send(ApprovalAnswer { choice, text: Some(text.to_string()), option_index: None }).is_ok()
}

fn send_answer(matches: impl Fn(&PendingApproval) -> bool, answer: ApprovalAnswer) -> bool {
    let Ok(runs) = live().lock() else { return false };
    runs.values().filter_map(|run| run.approval.as_ref()).find(|approval| matches(approval)).is_some_and(|approval| approval.sender.send(answer).is_ok())
}

fn telegram_buttons(approval_id: &str, kind: ApprovalKind, options: &[String]) -> Vec<(String, String)> {
    let data = |choice: &str| format!("{TELEGRAM_CALLBACK_PREFIX}{approval_id}:{choice}");
    match kind {
        ApprovalKind::Clarification => options
            .iter()
            .enumerate()
            .map(|(index, option)| (option.chars().take(crate::backend::telegram_bot::MAX_BUTTON_CHARS).collect(), data(&format!("o{index}"))))
            .collect(),
        ApprovalKind::Confirmation | ApprovalKind::Plan => vec![("Confirmar".to_string(), data("c")), ("Confirmar todos".to_string(), data("a")), ("Cancelar".to_string(), data("x"))],
    }
}

/// Waits for the person's answer to a pause of an AI node, on the run's
/// channel. The time it waits does not count for the run's limit.
#[allow(clippy::too_many_arguments)]
fn ask(
    app: &AppHandle,
    library_id: &str,
    run_id: &str,
    workflow: &str,
    node: &str,
    channel: &ApprovalChannel,
    interaction: &PendingInteraction,
    operation: &OperationToken,
    control: &RequestControl,
    deadline: &AtomicI64,
) -> Result<ResumeDecision, String> {
    let started = Instant::now();
    let decision = match channel {
        ApprovalChannel::AiTask { task_id } => crate::ai_task_runner::approve_inside_step(app, library_id, task_id, interaction, operation),
        ApprovalChannel::Panel | ApprovalChannel::Telegram { .. } => wait_for_answer(app, library_id, run_id, workflow, node, channel, interaction, operation, control),
    };
    deadline.fetch_add(started.elapsed().as_millis() as i64, Ordering::SeqCst);
    decision
}

#[allow(clippy::too_many_arguments)]
fn wait_for_answer(
    app: &AppHandle,
    library_id: &str,
    run_id: &str,
    workflow: &str,
    node: &str,
    channel: &ApprovalChannel,
    interaction: &PendingInteraction,
    operation: &OperationToken,
    control: &RequestControl,
) -> Result<ResumeDecision, String> {
    let (kind, title, detail, options) = crate::ai_task_runner::approval_texts(interaction);
    let id = Uuid::new_v4().simple().to_string()[..8].to_string();
    let telegram = match channel {
        ApprovalChannel::Telegram { chat_id } => {
            let text = format!("**Workflow «{workflow}» · nodo {node}**\n{title}\n\n{}", detail.chars().take(3_000).collect::<String>());
            crate::telegram_worker::send_task_message(app, library_id, *chat_id, &text, telegram_buttons(&id, kind, &options)).map(|message| (*chat_id, message))
        }
        _ => None,
    };
    let (sender, receiver) = mpsc::channel();
    if let Ok(mut runs) = live().lock() {
        if let Some(run) = runs.get_mut(run_id) {
            run.approval = Some(PendingApproval { id: id.clone(), node: node.to_string(), kind, title: title.clone(), detail, options, telegram, sender });
        }
    }
    publish(app, run_id);
    let started = Instant::now();
    let outcome = loop {
        match receiver.recv_timeout(Duration::from_secs(1)) {
            Ok(answer) => match crate::ai_task_runner::decision_for(interaction, operation, &answer) {
                Ok((decision, mark)) => break Ok((decision, mark)),
                Err(_) => continue,
            },
            Err(mpsc::RecvTimeoutError::Timeout) if control.is_cancelled() => break Err("Se canceló el workflow.".to_string()),
            Err(mpsc::RecvTimeoutError::Timeout) if started.elapsed() > APPROVAL_TIMEOUT => break Err("Nadie respondió la confirmación en un día.".to_string()),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break Err("Se canceló el workflow.".to_string()),
        }
    };
    if let Ok(mut runs) = live().lock() {
        if let Some(run) = runs.get_mut(run_id) {
            run.approval = None;
        }
    }
    publish(app, run_id);
    if let Some((chat_id, message_id)) = telegram {
        let mark = match &outcome {
            Ok((_, mark)) => mark.clone(),
            Err(error) => error.clone(),
        };
        let escape = crate::backend::formatting::escape_telegram_html;
        let html = format!("<b>Workflow «{}» · nodo {}</b>\n{}\n\n<i>{}</i>", escape(workflow), escape(node), escape(&title.chars().take(1_000).collect::<String>()), escape(&mark));
        crate::telegram_worker::mark_task_message(app, library_id, chat_id, message_id, &html);
    }
    outcome.map(|(decision, _)| decision)
}

// ---------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------

/// How a run was asked for.
pub(crate) struct RunOptions {
    pub trigger: RunTrigger,
    pub approvals: ApprovalChannel,
    /// The workflows running above this one (an AI node's tools).
    pub chain: Vec<String>,
    pub timeout: Option<Duration>,
    /// The run may not change anything: only a read-only workflow runs.
    pub read_only: bool,
    /// A cancellation of whoever asked for it reaches the run.
    pub parent: Option<RequestControl>,
    /// The id the run takes (the panel knows it before it starts).
    pub run_id: Option<String>,
}

/// How a run ended: its view, its whole output and the images of the
/// output (name and PNG).
pub(crate) struct FinishedRun {
    pub view: RunView,
    pub output: Option<Map<String, Value>>,
    pub images: Vec<(String, Vec<u8>)>,
}

/// Answers one turn of an AI node: the model through the backend
/// ([`ai_turn`]) or, in the tests, a simulated provider.
type AiTurn = fn(&NodeContext, &flows::AiNodeConfig, &WorkflowNodeTurn, Vec<BackendMessage>, Instant) -> Result<String, String>;

/// Runs a workflow of the library to its end on this computer.
pub(crate) fn run(app: &AppHandle, library_id: &str, name: &str, inputs: &Value, options: RunOptions) -> Result<FinishedRun, BackendError> {
    run_with(app, library_id, name, inputs, options, ai_turn)
}

fn run_with(app: &AppHandle, library_id: &str, name: &str, inputs: &Value, options: RunOptions, ai: AiTurn) -> Result<FinishedRun, BackendError> {
    if run_unavailable(app).is_some() {
        return Err(unavailable(app));
    }
    let name = flows::validate_name(name)?;
    flows::check_nesting(&options.chain, &name)?;
    let workflow = read_workflow(app, library_id, &name)?.ok_or_else(|| not_found(&name))?;
    let parts = CatalogParts::load(app, library_id);
    let validation = validate(&workflow, &parts.catalog());
    if options.read_only && !validation.read_only {
        return Err(BackendError::invalid_input(format!(
            "Esta corrida solo lee: puede correr solo workflows de solo lectura, y {name} tiene scripts sin readonly: true, un nodo IA que escribe o un nodo Imagen."
        )));
    }
    // Before the first node: a workflow never does half its work and fails
    // at its image.
    if let (true, Some(reason)) = (workflow.uses_images(), parts.images) {
        return Err(BackendError::new(BackendErrorCode::Unsupported, format!("El workflow {name} genera imágenes: {reason}"), false));
    }
    let run_id = options.run_id.clone().unwrap_or_else(|| Uuid::new_v4().to_string());
    let timeout = options.timeout.unwrap_or_else(|| workflow.run_timeout());
    let mut machine = RunMachine::start(&run_id, workflow, &validation, inputs, options.trigger, now_ms())?;
    let folder = run_folder(app, &run_id)?;
    let root = crate::agent_scripts::library_root(app, library_id)?;
    let control = RequestControl::new(None);
    if let Ok(mut runs) = live().lock() {
        runs.insert(run_id.clone(), LiveRun { library_id: library_id.to_string(), view: machine.view().clone(), control: control.clone(), approval: None, approvals: options.approvals.clone() });
    }
    let _ = store_run(app, library_id, machine.view());
    publish(app, &run_id);
    log::info!("[notia:workflows] corre un workflow ({} nodos)", machine.view().nodes.len());

    // The run's time (moved later while it waits for the person) and a
    // cancellation of whoever asked reach the node that works.
    let deadline = Arc::new(AtomicI64::new(now_ms() + timeout.as_millis() as i64));
    let timed_out = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    {
        let (deadline, timed_out, parent) = (Arc::clone(&deadline), Arc::clone(&timed_out), options.parent.clone());
        crate::image_generation::cancel_when(&control, Arc::clone(&done), move || {
            let late = now_ms() > deadline.load(Ordering::SeqCst);
            if late {
                timed_out.store(true, Ordering::SeqCst);
            }
            late || parent.as_ref().is_some_and(RequestControl::is_cancelled)
        });
    }
    let context = NodeContext { app, library_id, run_id: &run_id, root: &root, folder: &folder, parts: &parts, options: &options, control: &control, deadline: &deadline, ai };
    loop {
        if control.is_cancelled() {
            let reason = timed_out.load(Ordering::SeqCst).then(|| format!("Se cortó por tiempo ({} min).", timeout.as_secs() / 60));
            machine.cancel(reason.as_deref(), now_ms());
            break;
        }
        let step = match machine.next(now_ms()) {
            Next::Finished => break,
            Next::Node(step) => step,
        };
        update_live(&run_id, machine.view());
        publish(app, &run_id);
        let started = Instant::now();
        let outcome = run_node(&context, &mut machine, &step);
        if control.is_cancelled() {
            continue;
        }
        let now = now_ms();
        match outcome {
            Ok(NodeOutcome::Done(outputs)) => {
                let _ = machine.succeed(&step.id, outputs, now);
            }
            Ok(NodeOutcome::Stopped(reason, outputs)) => machine.stop(&step.id, &reason, outputs, now),
            Err(error) => machine.fail(&step.id, &error, now),
        }
        log::info!("[notia:workflows] nodo {} ({:?}) terminó en {} s", step.id, step.kind, started.elapsed().as_secs());
        update_live(&run_id, machine.view());
        let _ = store_run(app, library_id, machine.view());
        publish(app, &run_id);
    }
    done.store(true, Ordering::SeqCst);
    machine.finish(now_ms());
    let view = machine.view().clone();
    log::info!("[notia:workflows] workflow {}", view.status.label().to_lowercase());
    let _ = store_run(app, library_id, &view);
    update_live(&run_id, &view);
    publish(app, &run_id);
    if let Ok(mut runs) = live().lock() {
        runs.remove(&run_id);
    }
    let output = machine.output().cloned();
    let images = output_images(&machine, &folder);
    Ok(FinishedRun { view, output, images })
}

/// The images of the workflow's output, as PNG, named for the reply.
fn output_images(machine: &RunMachine, folder: &Path) -> Vec<(String, Vec<u8>)> {
    let Some(output) = machine.output() else { return Vec::new() };
    let image_outputs = machine.workflow().outputs.iter().filter(|port| port.kind == ParameterKind::Image);
    image_outputs
        .filter_map(|port| {
            let id = image_node::image_id(output.get(&port.name)?)?;
            let png = std::fs::read(image_path(folder, id)?).ok()?;
            Some((port.name.clone(), png))
        })
        .collect()
}

struct NodeContext<'a> {
    app: &'a AppHandle,
    library_id: &'a str,
    run_id: &'a str,
    root: &'a Path,
    folder: &'a Path,
    parts: &'a CatalogParts,
    options: &'a RunOptions,
    control: &'a RequestControl,
    deadline: &'a AtomicI64,
    ai: AiTurn,
}

enum NodeOutcome {
    Done(Map<String, Value>),
    Stopped(String, Map<String, Value>),
}

fn run_node(context: &NodeContext, machine: &mut RunMachine, step: &NodeStep) -> Result<NodeOutcome, String> {
    let node = machine.workflow().node(&step.id).cloned().ok_or_else(|| "El nodo ya no está en el workflow.".to_string())?;
    match step.kind {
        NodeKind::Script => run_script_node(context, &node, step).map(NodeOutcome::Done),
        NodeKind::Image => run_image_node(context, machine.workflow(), &node, step).map(NodeOutcome::Done),
        NodeKind::Ai => {
            let answer = run_ai_node(context, machine, &node, step)?;
            if let Some(reason) = answer.stop.clone() {
                return Ok(NodeOutcome::Stopped(reason, ai_node::node_outputs(&answer)));
            }
            if let Some(branch) = answer.branch.as_deref() {
                machine.choose_branch(&step.id, branch)?;
            }
            Ok(NodeOutcome::Done(ai_node::node_outputs(&answer)))
        }
    }
}

fn tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        text.to_string()
    } else {
        format!("…{}", text.chars().skip(count - max).collect::<String>())
    }
}

fn run_script_node(context: &NodeContext, node: &flows::Node, step: &NodeStep) -> Result<Map<String, Value>, String> {
    let name = node.script.as_deref().unwrap_or_default();
    let script = context.parts.scripts.iter().find(|script| script.name == name).ok_or_else(|| format!("No hay un script {name} en .agent/scripts."))?;
    if context.options.read_only {
        crate::backend::agent_scripts::check_read_only_run(script).map_err(|error| error.message)?;
    }
    // An image reaches the script as the path of its PNG.
    let mut arguments = step.arguments.clone();
    for input in step.ports.inputs.iter().filter(|port| port.port_kind == PortKind::Typed(ParameterKind::Image)) {
        if let Some(value) = arguments.get_mut(&input.name) {
            let path = image_node::image_id(value).and_then(|id| image_path(context.folder, id)).filter(|path| path.is_file()).ok_or_else(|| format!("La imagen de {} no está en la corrida.", input.name))?;
            value["path"] = json!(path.to_string_lossy());
        }
    }
    let arguments = Value::Object(arguments);
    script.check_arguments(&arguments).map_err(|error| error.message)?;
    let finished = crate::agent_scripts::run_script(context.control, context.root, script, &arguments, node.timeout(), Some(context.folder)).map_err(|error| error.message)?;
    let stdout = finished.stdout.trim();
    match finished.end {
        RunEnd::Exited(Some(0)) => {}
        RunEnd::Exited(code) => {
            let stderr = tail(finished.stderr.trim(), 2_000);
            return Err(format!("El script terminó con el código {}{}", code.map_or("desconocido".to_string(), |code| code.to_string()), if stderr.is_empty() { String::new() } else { format!(": {stderr}") }));
        }
        RunEnd::TimedOut => return Err(format!("El script se cortó por tiempo ({} s).", node.timeout().as_secs())),
    }
    let parsed = serde_json::from_str::<Value>(stdout).ok();
    let missing = script.missing_outputs(parsed.as_ref());
    if !missing.is_empty() {
        return Err(format!("El script no devolvió las salidas declaradas: {}.", missing.join(", ")));
    }
    let result = parsed.clone().unwrap_or_else(|| Value::String(stdout.to_string()));
    let mut outputs = Map::new();
    for output in &script.outputs {
        let mut value = parsed.as_ref().and_then(|parsed| parsed.get(&output.name)).cloned().unwrap_or(Value::Null);
        if output.kind == ParameterKind::Image {
            value = adopt_script_image(context.folder, &value).map_err(|error| format!("La salida {}: {error}", output.name))?;
        }
        outputs.insert(output.name.clone(), value);
    }
    outputs.insert(flows::RESULT_PORT.to_string(), result);
    Ok(outputs)
}

/// An image a script returned (`{ "path": … }` inside the run's folder),
/// kept as a PNG of the run.
fn adopt_script_image(folder: &Path, value: &Value) -> Result<Value, String> {
    if let Some(id) = image_node::image_id(value) {
        if image_path(folder, id).is_some_and(|path| path.is_file()) {
            return Ok(value.clone());
        }
    }
    let path = value.get("path").and_then(Value::as_str).ok_or("falta path con la ruta de la imagen")?;
    let canonical_folder = folder.canonicalize().map_err(|_| "la carpeta de la corrida no existe".to_string())?;
    let canonical = Path::new(path).canonicalize().map_err(|_| "la imagen no existe".to_string())?;
    if !canonical.starts_with(&canonical_folder) {
        return Err("la imagen tiene que quedar dentro de la carpeta NOTIA_WORKFLOW_RUN".to_string());
    }
    let image = image::open(&canonical).map_err(|_| "no es una imagen válida".to_string())?;
    let id = format!("img-{}", Uuid::new_v4().simple());
    let target = image_path(folder, &id).ok_or("id inválido")?;
    image.save_with_format(&target, image::ImageFormat::Png).map_err(|_| "no se pudo guardar la imagen".to_string())?;
    Ok(image_node::image_value(&id, image.width(), image.height()))
}

fn run_image_node(context: &NodeContext, workflow: &Workflow, node: &flows::Node, step: &NodeStep) -> Result<Map<String, Value>, String> {
    let config = node.image.clone().unwrap_or_default();
    let image_step = image_node::job(&config, &step.arguments, crate::image_generation::random_seed())?;
    let reference = if image_step.edit {
        let id = step.arguments.get("image").and_then(image_node::image_id).ok_or("La imagen a editar no está en la corrida.")?;
        let png = std::fs::read(image_path(context.folder, id).ok_or("id inválido")?).map_err(|_| "La imagen a editar no está en la corrida.".to_string())?;
        Some(base64::engine::general_purpose::STANDARD.encode(png))
    } else {
        None
    };
    let (png, job) = crate::image_generation::draw(context.app, context.library_id, context.control, image_step.job, reference).map_err(|error| error.message)?;
    let size = job.size.unwrap_or((1024, 1024));
    let id = format!("img-{}", Uuid::new_v4().simple());
    std::fs::write(image_path(context.folder, &id).ok_or("id inválido")?, &png).map_err(|_| "No se pudo guardar la imagen en la corrida.".to_string())?;
    if let Some(folder) = config.save_to.as_deref() {
        save_copy(context, folder, &format!("{}-{}", workflow.name, node.id), &png).map_err(|error| format!("La imagen se generó pero no se pudo guardar en {folder}: {}", error.message))?;
    }
    Ok(image_node::node_outputs(&id, size, job.seed))
}

/// A copy of an Image node's image in a folder of the library.
fn save_copy(context: &NodeContext, folder: &str, stem: &str, png: &[u8]) -> Result<(), BackendError> {
    let registry = context.app.state::<LibraryBindingRegistry>();
    let picker = context.app.state::<crate::mobile_directory_picker::AndroidDirectoryPickerState>();
    crate::filesystem::commands::ensure_library_folders(registry.inner(), picker.inner(), context.library_id, folder)?;
    let stamp = chrono::Local::now().format("%Y-%m-%d-%H-%M-%S").to_string();
    let path = format!("{}/{stem}-{stamp}.png", folder.trim_matches('/'));
    crate::library_documents::with_documents(context.app, context.library_id, |documents| documents.adapter.write_binary_locator(&documents.locator(&path)?, png))
}

/// The AI node's turn: a request of the Owner with the node's agent and
/// the tools of its mode; a pause waits for the run's channel. An answer
/// Notia cannot read is sent back once to be fixed.
fn run_ai_node(context: &NodeContext, machine: &RunMachine, node: &flows::Node, step: &NodeStep) -> Result<ai_node::AiAnswer, String> {
    let config = node.ai.clone().ok_or("Falta la configuración del nodo IA.")?;
    let workflow = machine.workflow().name.clone();
    let request = ai_node::request(&config, &workflow, &node.id, &step.arguments, &machine.state_summary());
    let images = ai_node::image_inputs(&config, &step.arguments)
        .into_iter()
        .filter_map(|name| {
            let id = image_node::image_id(step.arguments.get(name)?)?;
            std::fs::read(image_path(context.folder, id)?).ok()
        })
        .map(|png| base64::engine::general_purpose::STANDARD.encode(png))
        .collect::<Vec<_>>();
    let mut chain = context.options.chain.clone();
    chain.push(workflow.clone());
    let turn = WorkflowNodeTurn { run_id: context.run_id.to_string(), workflow: workflow.clone(), node: node.id.clone(), tools: config.tools, chain };
    let deadline = Instant::now() + node.timeout();
    let mut messages = vec![BackendMessage { role: MessageRole::User, content: request, images, attachments: Vec::new() }];
    let answer = (context.ai)(context, &config, &turn, messages.clone(), deadline)?;
    match ai_node::parse_answer(&config, &answer) {
        Ok(parsed) => Ok(parsed),
        Err(error) => {
            log::warn!("[notia:workflows] el nodo IA {} respondió sin el formato; se le pide corregir", node.id);
            messages.push(BackendMessage { role: MessageRole::Assistant, content: answer, images: Vec::new(), attachments: Vec::new() });
            messages.push(BackendMessage { role: MessageRole::User, content: ai_node::correction(&error), images: Vec::new(), attachments: Vec::new() });
            let fixed = (context.ai)(context, &config, &turn, messages, deadline)?;
            ai_node::parse_answer(&config, &fixed).map_err(|error| format!("La respuesta del nodo IA no sirvió dos veces: {error}."))
        }
    }
}

fn node_context(library_id: &str) -> BackendRequestContext {
    BackendRequestContext {
        request_id: format!("workflow-node-{}", Uuid::new_v4().simple()),
        library_id: library_id.to_string(),
        actor: BackendActor { library_user_id: crate::backend::OWNER_LIBRARY_USER_ID.to_string(), external_identity: None },
        channel: BackendChannel::App,
        scope: BackendScope::Library,
        persistence_policy: PersistencePolicy::Persistent,
    }
}

fn ai_turn(context: &NodeContext, config: &flows::AiNodeConfig, turn: &WorkflowNodeTurn, messages: Vec<BackendMessage>, deadline: Instant) -> Result<String, String> {
    let app = context.app;
    let runtime = app.state::<crate::backend_runtime::BackendRuntimeState>().inner().clone();
    if let Some(config) = crate::library_config::read_library_config(app, context.library_id).ok().flatten() {
        runtime.configure_from_library_config(&config).map_err(|error| error.message)?;
    }
    let request_context = node_context(context.library_id);
    let idempotency_key = format!("{}:{}", context.library_id, request_context.request_id);
    let mut request = BackendRequest::Run(AgentRequest {
        context: request_context.clone(),
        messages,
        snapshot: None,
        tools: Vec::new(),
        attachments: Vec::new(),
        idempotency_key: idempotency_key.clone(),
        prompt_name: config.agent.clone(),
        tool_access: Default::default(),
        library_search: config.tools != ToolMode::None,
        autonomous: false,
        scheduled_action: None,
        webhook_call: None,
        tool_areas: None,
        thinking: None,
        conversational: false,
        prompt_contexts: None,
        origin_chat: None,
        fixed_prompt: config.agent.is_some(),
        ai_task: None,
        workflow_node: Some(turn.clone()),
    });
    // The node's time and a cancellation of the run stop its turn.
    let finished = Arc::new(AtomicBool::new(false));
    {
        let (finished, control, app, cancel_context, key) = (Arc::clone(&finished), context.control.clone(), app.clone(), request_context.clone(), idempotency_key.clone());
        crate::host::async_runtime::spawn(async move {
            while !finished.load(Ordering::SeqCst) {
                if control.is_cancelled() || Instant::now() > deadline {
                    let _ = crate::host::async_runtime::spawn_blocking(move || {
                        let runtime = app.state::<crate::backend_runtime::BackendRuntimeState>().inner().clone();
                        let registry = app.state::<LibraryBindingRegistry>();
                        let _ = crate::backend_runtime::execute_backend_request(&app, cancel_envelope(&cancel_context, &key, None), &runtime, registry.inner());
                    })
                    .await;
                    return;
                }
                tokio::time::sleep(POLL).await;
            }
        });
    }
    let result = loop {
        let registry = app.state::<LibraryBindingRegistry>();
        let response = crate::backend_runtime::execute_backend_request(app, BackendRequestEnvelope { protocol_version: ProtocolVersion::default(), request }, &runtime, registry.inner());
        if Instant::now() > deadline {
            break Err(format!("El nodo IA se cortó por tiempo ({} min).", (deadline.saturating_duration_since(Instant::now()).as_secs() / 60).max(1)));
        }
        if context.control.is_cancelled() {
            break Err("Se canceló el workflow.".to_string());
        }
        let response = match response {
            Ok(envelope) => envelope.response,
            Err(error) => {
                crate::backend_runtime::log_request_failure(&runtime, "workflow", &request_context, &error);
                break Err(error.message);
            }
        };
        match response {
            BackendResponse::Result { response } => {
                if response.changed {
                    let _ = app.emit(crate::telegram_worker::LIBRARY_CHANGED_EVENT, context.library_id);
                }
                break Ok(response.response.markdown);
            }
            BackendResponse::Error { error, .. } => break Err(error.message),
            BackendResponse::Operation { status } | BackendResponse::Resumed { status, .. } => {
                let (Some(operation), Some(interaction)) = (status.operation.clone(), status.interaction.clone()) else {
                    break Err("El nodo IA no devolvió una respuesta final.".to_string());
                };
                if config.tools != ToolMode::Write && !matches!(interaction, PendingInteraction::Clarification(_)) {
                    cancel_turn(app, &runtime, &request_context, &idempotency_key, operation);
                    break Err("El nodo IA pidió confirmar un cambio, pero su modo de herramientas no escribe.".to_string());
                }
                let decision = match ask(app, context.library_id, context.run_id, &turn.workflow, &turn.node, &context.options.approvals, &interaction, &operation, context.control, context.deadline) {
                    Ok(decision) => decision,
                    Err(error) => {
                        cancel_turn(app, &runtime, &request_context, &idempotency_key, operation);
                        break Err(error);
                    }
                };
                request = BackendRequest::Resume(ResumeRequest {
                    context: request_context.clone(),
                    idempotency_key: idempotency_key.clone(),
                    request_id: request_context.request_id.clone(),
                    operation,
                    last_event_sequence: status.last_event_sequence,
                    decision,
                });
            }
            _ => break Err("El nodo IA no devolvió una respuesta final.".to_string()),
        }
    };
    finished.store(true, Ordering::SeqCst);
    result
}

fn cancel_turn(app: &AppHandle, runtime: &crate::backend_runtime::BackendRuntimeState, context: &BackendRequestContext, idempotency_key: &str, operation: OperationToken) {
    let registry = app.state::<LibraryBindingRegistry>();
    let _ = crate::backend_runtime::execute_backend_request(app, cancel_envelope(context, idempotency_key, Some(operation)), runtime, registry.inner());
}

fn cancel_envelope(context: &BackendRequestContext, idempotency_key: &str, operation: Option<OperationToken>) -> BackendRequestEnvelope {
    BackendRequestEnvelope {
        protocol_version: ProtocolVersion::default(),
        request: BackendRequest::Cancel(crate::backend::CancelRequest {
            context: context.clone(),
            idempotency_key: idempotency_key.to_string(),
            request_id: context.request_id.clone(),
            operation,
        }),
    }
}

// ---------------------------------------------------------------------------
// The agent's tools
// ---------------------------------------------------------------------------

/// Where a request of the agent sends the confirmations of the workflows it
/// runs, and what it is.
pub(crate) struct ToolRun<'a> {
    pub request_id: &'a str,
    pub control: &'a RequestControl,
    pub read_only: bool,
    pub trigger: RunTrigger,
    pub approvals: ApprovalChannel,
    /// The workflows running above, when the request is an AI node's turn.
    pub chain: Vec<String>,
}

/// Lists the workflows in the description of `run_workflow`.
pub(crate) fn describe_workflows(app: &AppHandle, library_id: &str, tools_list: &mut [crate::backend::ToolDefinition]) {
    let Some(tool) = tools_list.iter_mut().find(|tool| tool.name == tools::RUN_TOOL) else { return };
    let (found, _) = summaries(app, library_id);
    tool.description = tools::run_tool_description(&tool.description, &found);
}

/// The confirmation of a workflow the agent saves or deletes.
pub(crate) fn preview(app: &AppHandle, context: &BackendRequestContext, name: &str, arguments: &Value) -> Result<(String, String), BackendError> {
    match name {
        tools::SAVE_TOOL => {
            let workflow = tools::save_definition(arguments)?;
            let parts = CatalogParts::load(app, &context.library_id);
            let validation = validate(&workflow, &parts.catalog());
            if !validation.valid {
                return Err(BackendError::invalid_input(format!("El workflow tiene errores y no se guarda; corregilos y volvé a intentar:\n{}", validation.errors_text())));
            }
            let old = read_workflow(app, &context.library_id, &workflow.name)?;
            Ok((tools::save_summary(&workflow, old.is_some()), tools::save_detail(old.as_ref(), &workflow)))
        }
        tools::DELETE_TOOL => {
            let name = tools::name_argument(arguments)?;
            let workflow = read_workflow(app, &context.library_id, &name)?.ok_or_else(|| not_found(&name))?;
            Ok((format!("Borrar el workflow {name}"), format!("{}\n\n```mermaid\n{}\n```", flows::workflow_path(&name), tools::diagram(&workflow))))
        }
        _ => Err(BackendError::invalid_input("La herramienta no confirma nada.")),
    }
}

pub(crate) fn execute_tool(app: &AppHandle, context: &BackendRequestContext, name: &str, arguments: &Value, run: ToolRun<'_>) -> Result<Value, BackendError> {
    let library_id = context.library_id.as_str();
    if run.read_only && tools::is_workflow_write_tool(name) {
        return Err(BackendError::invalid_input("Esta corrida solo lee: no puede guardar ni borrar workflows."));
    }
    match name {
        tools::LIST_TOOL => {
            let (found, unreadable) = summaries(app, library_id);
            Ok(tools::list_result(&found, &unreadable, crate::image_generation::unavailable_reason(app)))
        }
        tools::GET_TOOL => {
            let name = tools::name_argument(arguments)?;
            let workflow = read_workflow(app, library_id, &name)?.ok_or_else(|| not_found(&name))?;
            let parts = CatalogParts::load(app, library_id);
            Ok(tools::get_result(&workflow, &validate(&workflow, &parts.catalog())))
        }
        tools::SAVE_TOOL => {
            let workflow = tools::save_definition(arguments)?;
            let parts = CatalogParts::load(app, library_id);
            let validation = validate(&workflow, &parts.catalog());
            if !validation.valid {
                return Err(BackendError::invalid_input(format!("El workflow tiene errores y no se guardó:\n{}", validation.errors_text())));
            }
            let replaced = write_workflow(app, library_id, &workflow)?;
            let result = tools::saved_result(&workflow, replaced, &validation);
            Ok(if context.channel == BackendChannel::App { tools::with_open_link(result, &workflow.name) } else { result })
        }
        tools::DELETE_TOOL => {
            let name = tools::name_argument(arguments)?;
            delete_file(app, library_id, &name)?;
            Ok(tools::deleted_result(&name))
        }
        tools::RUN_TOOL => {
            let request = tools::RunRequest::from_arguments(arguments)?;
            let options = RunOptions {
                trigger: run.trigger,
                approvals: run.approvals,
                chain: run.chain,
                timeout: request.timeout,
                read_only: run.read_only,
                parent: Some(run.control.clone()),
                run_id: None,
            };
            let finished = run_tool_workflow(app, library_id, &request, options)?;
            // The images of the output go with the reply, like the ones the
            // agent generates.
            let names = finished
                .images
                .into_iter()
                .map(|(port, png)| crate::image_generation::keep_for_reply(run.request_id, &format!("{}-{port}", request.name), "png", "image/png", base64::engine::general_purpose::STANDARD.encode(png)))
                .collect::<Vec<_>>();
            let mut result = crate::backend::workflows::run::run_result(&finished.view, finished.output.as_ref());
            if !names.is_empty() {
                result["images"] = json!(names);
                result["imagesNote"] = json!("Las imágenes de la salida van adjuntas a tu respuesta.");
            }
            // A run inside an AI node or a task has nobody to open it.
            let in_app_chat = context.channel == BackendChannel::App && run_trigger_is_chat(&finished.view);
            Ok(if in_app_chat { tools::with_open_link(result, &request.name) } else { result })
        }
        _ => Err(BackendError::invalid_input("La herramienta no es de los workflows.")),
    }
}

fn run_trigger_is_chat(view: &RunView) -> bool {
    view.trigger == RunTrigger::Chat
}

fn run_tool_workflow(app: &AppHandle, library_id: &str, request: &tools::RunRequest, options: RunOptions) -> Result<FinishedRun, BackendError> {
    run(app, library_id, &request.name, &request.inputs, options)
}

// ---------------------------------------------------------------------------
// AI actions and AI tasks
// ---------------------------------------------------------------------------

/// The inputs a workflow asks for, to check the ones an AI action keeps.
pub(crate) fn signature(app: &AppHandle, library_id: &str, name: &str) -> Result<(Workflow, Validation), BackendError> {
    let workflow = read_workflow(app, library_id, name)?.ok_or_else(|| not_found(name))?;
    let parts = CatalogParts::load(app, library_id);
    let validation = validate(&workflow, &parts.catalog());
    Ok((workflow, validation))
}

/// What «Pedirle a la IA» tells the agent about the workflow on screen.
pub(crate) fn chat_context(app: &AppHandle, library_id: &str, name: &str) -> Result<String, BackendError> {
    let (workflow, validation) = signature(app, library_id, name)?;
    Ok(views::chat_context(&workflow, &validation))
}

/// Every workflow of the library, summarized (the planner's list).
pub(crate) fn library_summaries(app: &AppHandle, library_id: &str) -> Vec<WorkflowSummary> {
    summaries(app, library_id).0
}

// ---------------------------------------------------------------------------
// Panel commands
// ---------------------------------------------------------------------------

/// Library of a panel command; the workflows are the Owner's only.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowsContext {
    pub library_id: String,
    pub actor_library_user_id: String,
}

impl WorkflowsContext {
    fn library(&self) -> Result<String, BackendError> {
        if self.actor_library_user_id.trim() != crate::backend::OWNER_LIBRARY_USER_ID {
            return Err(owner_only());
        }
        Ok(self.library_id.clone())
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, BackendError> + Send + 'static) -> Result<T, BackendError> {
    crate::host::async_runtime::spawn_blocking(work).await.map_err(|_| storage("la operación no terminó"))?
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowList {
    pub workflows: Vec<WorkflowCard>,
    pub unreadable: Vec<String>,
    pub can_run: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_unavailable: Option<String>,
}

pub async fn workflow_list(app: AppHandle, context: WorkflowsContext) -> Result<WorkflowList, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let parts = CatalogParts::load(&app, &library_id);
        let (workflows, unreadable) = load_all(&app, &library_id)?;
        let runs = load_runs(&app, &library_id, None).unwrap_or_default();
        let catalog = parts.catalog();
        let cards = workflows
            .iter()
            .map(|workflow| WorkflowCard {
                summary: views::summary(workflow, &validate(workflow, &catalog)),
                last_run: runs.iter().find(|run| run.workflow == workflow.name).map(|run| LastRun {
                    id: run.id.clone(),
                    status: run.status,
                    status_label: run.status.label(),
                    started_ms: run.started_ms,
                    finished_ms: run.finished_ms,
                }),
            })
            .collect();
        Ok(WorkflowList { workflows: cards, unreadable, can_run: run_unavailable(&app).is_none(), run_unavailable: run_unavailable(&app).map(str::to_string) })
    })
    .await
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowDetail {
    pub workflow: Workflow,
    pub validation: Validation,
}

fn detail(workflow: Workflow, parts: &CatalogParts) -> WorkflowDetail {
    let validation = validate(&workflow, &parts.catalog());
    WorkflowDetail { workflow, validation }
}

pub async fn workflow_get(app: AppHandle, context: WorkflowsContext, name: String) -> Result<WorkflowDetail, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let workflow = read_workflow(&app, &library_id, &name)?.ok_or_else(|| not_found(&name))?;
        Ok(detail(workflow, &CatalogParts::load(&app, &library_id)))
    })
    .await
}

pub async fn workflow_palette(app: AppHandle, context: WorkflowsContext) -> Result<Palette, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let parts = CatalogParts::load(&app, &library_id);
        Ok(views::palette(&parts.catalog(), run_unavailable(&app)))
    })
    .await
}

/// Validates what the editor holds (live, with a short debounce): the
/// workflow normalized and its validation.
pub async fn validate_workflow(app: AppHandle, context: WorkflowsContext, definition: Value) -> Result<WorkflowDetail, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let workflow = flows::from_value(&definition)?;
        Ok(detail(workflow, &CatalogParts::load(&app, &library_id)))
    })
    .await
}

/// Applies a gesture of the editor to what it holds (without saving): the
/// workflow normalized and its validation.
pub async fn workflow_edit(app: AppHandle, context: WorkflowsContext, definition: Value, operation: flows::edit::EditOperation) -> Result<WorkflowDetail, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let parts = CatalogParts::load(&app, &library_id);
        let workflow = flows::edit::apply(flows::from_value(&definition)?, operation, &parts.catalog())?;
        Ok(detail(workflow, &parts))
    })
    .await
}

/// Saves what the editor holds; an invalid workflow is saved as a draft
/// (it does not run).
pub async fn workflow_save(app: AppHandle, context: WorkflowsContext, definition: Value) -> Result<WorkflowDetail, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let workflow = flows::from_value(&definition)?;
        flows::validate_name(&workflow.name)?;
        write_workflow(&app, &library_id, &workflow)?;
        Ok(detail(workflow, &CatalogParts::load(&app, &library_id)))
    })
    .await
}

/// A new, empty workflow.
pub async fn workflow_create(app: AppHandle, context: WorkflowsContext, name: String) -> Result<WorkflowDetail, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let name = flows::validate_name(&name)?;
        if read_workflow(&app, &library_id, &name)?.is_some() {
            return Err(BackendError::new(BackendErrorCode::Conflict, format!("Ya hay un workflow {name}."), false));
        }
        let workflow = Workflow::empty(&name);
        write_workflow(&app, &library_id, &workflow)?;
        Ok(detail(workflow, &CatalogParts::load(&app, &library_id)))
    })
    .await
}

pub async fn workflow_duplicate(app: AppHandle, context: WorkflowsContext, name: String, new_name: String) -> Result<WorkflowDetail, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let new_name = flows::validate_name(&new_name)?;
        if read_workflow(&app, &library_id, &new_name)?.is_some() {
            return Err(BackendError::new(BackendErrorCode::Conflict, format!("Ya hay un workflow {new_name}."), false));
        }
        let mut workflow = read_workflow(&app, &library_id, &name)?.ok_or_else(|| not_found(&name))?;
        workflow.name = new_name;
        write_workflow(&app, &library_id, &workflow)?;
        Ok(detail(workflow, &CatalogParts::load(&app, &library_id)))
    })
    .await
}

pub async fn workflow_delete(app: AppHandle, context: WorkflowsContext, name: String) -> Result<(), BackendError> {
    blocking(move || delete_file(&app, &context.library()?, &name)).await
}

/// Starts a run from the panel; its progress arrives by `RUN_PROGRESS_EVENT`.
/// Returns its id.
pub async fn workflow_run(app: AppHandle, context: WorkflowsContext, name: String, inputs: Value) -> Result<String, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        if run_unavailable(&app).is_some() {
            return Err(unavailable(&app));
        }
        // The checks a run makes before its first node answer the panel now.
        let (workflow, validation) = signature(&app, &library_id, &name)?;
        let typed = inputs.as_object().cloned().unwrap_or_default();
        let inputs = Value::Object(flows::edit::form_values(&workflow.inputs, &typed).map_err(|errors| {
            BackendError::invalid_input(errors.into_iter().map(|(name, error)| format!("{name}: {error}")).collect::<Vec<_>>().join(" "))
        })?);
        RunMachine::start("check", workflow, &validation, &inputs, RunTrigger::Manual, 0)?;
        let run_id = Uuid::new_v4().to_string();
        let (thread_app, id) = (app.clone(), run_id.clone());
        std::thread::Builder::new()
            .name("notia-workflow-run".into())
            .spawn(move || {
                let options = RunOptions { trigger: RunTrigger::Manual, approvals: ApprovalChannel::Panel, chain: Vec::new(), timeout: None, read_only: false, parent: None, run_id: Some(id) };
                if let Err(error) = run(&thread_app, &library_id, &name, &inputs, options) {
                    log::error!("[notia:workflows] la corrida no empezó: {:?}", error.code);
                }
            })
            .map_err(|_| storage("no se pudo iniciar la corrida"))?;
        Ok(run_id)
    })
    .await
}

pub async fn workflow_cancel(app: AppHandle, context: WorkflowsContext, run_id: String) -> Result<(), BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let cancelled = live().lock().ok().and_then(|runs| runs.get(&run_id).filter(|run| run.library_id == library_id).map(|run| run.control.clone()));
        match cancelled {
            Some(control) => {
                control.cancel();
                publish(&app, &run_id);
                Ok(())
            }
            None => Err(BackendError::new(BackendErrorCode::NotFound, "La corrida ya terminó.", false)),
        }
    })
    .await
}

pub async fn workflow_runs(app: AppHandle, context: WorkflowsContext, name: Option<String>) -> Result<Vec<RunView>, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let mut runs = load_runs(&app, &library_id, name.as_deref())?;
        // A live run shows its latest state.
        if let Ok(live) = live().lock() {
            for run in &mut runs {
                if let Some(current) = live.get(&run.id) {
                    *run = current.view.clone();
                }
            }
        }
        Ok(runs)
    })
    .await
}

pub async fn workflow_run_get(app: AppHandle, context: WorkflowsContext, run_id: String) -> Result<RunProgress, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let current = live().lock().ok().and_then(|runs| {
            runs.get(&run_id).filter(|run| run.library_id == library_id).map(|run| RunProgress { library_id: library_id.clone(), run: run.view.clone(), approval: run.approval.as_ref().map(approval_view) })
        });
        if let Some(current) = current {
            return Ok(current);
        }
        let run = load_run(&app, &library_id, &run_id)?.ok_or_else(|| BackendError::new(BackendErrorCode::NotFound, "La corrida ya no existe.", false))?;
        Ok(RunProgress { library_id, run, approval: None })
    })
    .await
}

/// The approvals the runs of this library wait for in the app.
pub async fn workflow_approvals(_app: AppHandle, context: WorkflowsContext) -> Result<Vec<RunProgress>, BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        Ok(live()
            .lock()
            .map(|runs| {
                runs.values()
                    .filter(|run| run.library_id == library_id)
                    .filter_map(|run| run.approval.as_ref().map(|approval| RunProgress { library_id: library_id.clone(), run: run.view.clone(), approval: Some(approval_view(approval)) }))
                    .collect()
            })
            .unwrap_or_default())
    })
    .await
}

pub async fn workflow_answer(_app: AppHandle, context: WorkflowsContext, run_id: String, approval_id: String, answer: ApprovalAnswer) -> Result<(), BackendError> {
    blocking(move || {
        let library_id = context.library()?;
        let owned = live().lock().map(|runs| runs.get(&run_id).is_some_and(|run| run.library_id == library_id)).unwrap_or(false);
        if !owned || !send_answer(|approval| approval.id == approval_id, answer) {
            return Err(BackendError::new(BackendErrorCode::NotFound, "Esa confirmación ya no espera respuesta.", false));
        }
        Ok(())
    })
    .await
}

/// An image of a run, as Base64 PNG, for the node's thumbnail.
pub async fn workflow_image(app: AppHandle, context: WorkflowsContext, run_id: String, image_id: String) -> Result<String, BackendError> {
    blocking(move || {
        context.library()?;
        let run_id = Uuid::parse_str(&run_id).map_err(|_| BackendError::invalid_input("La corrida no es válida."))?.to_string();
        let path = image_path(&run_folder(&app, &run_id)?, &image_id).ok_or_else(|| BackendError::invalid_input("La imagen no es válida."))?;
        let png = std::fs::read(path).map_err(|_| BackendError::new(BackendErrorCode::NotFound, "La imagen ya no está.", false))?;
        Ok(base64::engine::general_purpose::STANDARD.encode(png))
    })
    .await
}

/// Deletes the runs of a week ago (and their folders) of the open library.
fn clean_up(app: &AppHandle) {
    if let Some(library) = crate::library_catalog::selected_library(app) {
        if let Err(error) = write_db(app, &library.id, |connection| delete_expired(connection, now_ms())) {
            log::error!("[notia:workflows] no se pudieron limpiar las corridas: {:?}", error.code);
        }
    }
}

/// Plugin that cleans the old runs every hour.
pub(crate) fn init() -> crate::host::plugin::TauriPlugin<crate::host::Wry> {
    crate::host::plugin::Builder::new("workflows")
        .setup(|app, _api| {
            if let Ok(root) = app.path().app_data_dir() {
                let _ = RUNS_FOLDER.set(root.join("workflow-runs"));
            }
            let app = app.clone();
            crate::host::async_runtime::every("workflows-cleanup", CLEANUP_INTERVAL, CLEANUP_INTERVAL, move || clean_up(&app));
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_image_must_stay_in_the_run_folder() {
        let folder = std::env::temp_dir().join(format!("notia-workflow-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&folder).expect("folder");
        let inside = folder.join("salida.png");
        image::RgbImage::new(4, 2).save(&inside).expect("png");
        let adopted = adopt_script_image(&folder, &json!({ "path": inside.to_string_lossy() })).expect("adopted");
        let id = image_node::image_id(&adopted).expect("id");
        assert!(image_path(&folder, id).expect("path").is_file());
        assert_eq!((adopted["width"].clone(), adopted["height"].clone()), (json!(4), json!(2)));
        let outside = std::env::temp_dir().join(format!("notia-afuera-{}.png", Uuid::new_v4().simple()));
        image::RgbImage::new(1, 1).save(&outside).expect("png");
        assert!(adopt_script_image(&folder, &json!({ "path": outside.to_string_lossy() })).expect_err("outside").contains("NOTIA_WORKFLOW_RUN"));
        assert!(adopt_script_image(&folder, &json!({ "path": folder.join("..").join("x.png").to_string_lossy() })).is_err());
        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::remove_file(&outside);
    }

    /// Two real scripts chained: the first one's output feeds the second,
    /// with the runner the workflows use and the run's state machine.
    #[test]
    #[ignore = "needs Python 3 on the PC"]
    fn two_scripts_run_chained_with_python() {
        use crate::backend::agent_scripts::{parse_script, SaveRequest};
        let root = std::env::temp_dir().join(format!("notia-workflow-lib-{}", Uuid::new_v4().simple()));
        let folder = crate::agent_scripts::scripts_folder(&root);
        std::fs::create_dir_all(&folder).expect("folder");
        let save = |arguments: Value| {
            let request = SaveRequest::from_arguments(&arguments).expect("request");
            std::fs::write(folder.join(format!("{}.py", request.name)), request.source()).expect("script");
            parse_script(&format!("{}.py", request.name), &request.source()).expect("parsed")
        };
        let duplicate = save(json!({
            "name": "duplicar", "description": "Duplica.", "readOnly": true,
            "parameters": [{ "name": "numeros", "type": "array", "required": true }],
            "outputs": [{ "name": "dobles", "type": "array" }],
            "code": "import json, sys\nargs = json.load(sys.stdin)\nprint(json.dumps({'dobles': [n * 2 for n in args['numeros']]}))\n",
        }));
        let sum = save(json!({
            "name": "sumar", "description": "Suma.", "readOnly": true,
            "parameters": [{ "name": "numeros", "type": "array", "required": true }],
            "outputs": [{ "name": "total", "type": "number" }],
            "code": "import json, sys\nargs = json.load(sys.stdin)\nprint(json.dumps({'total': sum(args['numeros'])}))\n",
        }));
        let workflow = flows::from_value(&json!({
            "version": 1, "name": "doble_suma",
            "inputs": [{ "name": "numeros", "type": "array", "required": true }],
            "outputs": [{ "name": "total", "type": "number" }],
            "nodes": [{ "id": "duplicar", "script": "duplicar", "position": { "x": 0, "y": 0 } }, { "id": "sumar", "script": "sumar", "position": { "x": 300, "y": 0 } }],
            "edges": [
                { "from": { "node": "$input", "port": "numeros" }, "to": { "node": "duplicar", "port": "numeros" } },
                { "from": { "node": "duplicar", "port": "dobles" }, "to": { "node": "sumar", "port": "numeros" } },
                { "from": { "node": "sumar", "port": "total" }, "to": { "node": "$output", "port": "total" } }
            ]
        }))
        .expect("workflow");
        let scripts = vec![duplicate, sum];
        let catalog = Catalog { scripts: &scripts, agents: &[], images: Availability::Available };
        let validation = validate(&workflow, &catalog);
        assert!(validation.valid && validation.read_only, "{:?}", validation.errors);
        let mut machine = RunMachine::start("r", workflow, &validation, &json!({ "numeros": [1, 2, 3.5] }), RunTrigger::Manual, 0).expect("start");
        let control = RequestControl::new(None);
        while let Next::Node(step) = machine.next(0) {
            let script = scripts.iter().find(|script| Some(&script.name) == machine.workflow().node(&step.id).and_then(|node| node.script.as_ref())).expect("script");
            let finished = crate::agent_scripts::run_script(&control, &root, script, &Value::Object(step.arguments.clone()), Duration::from_secs(30), Some(&root)).expect("run");
            assert_eq!(finished.end, RunEnd::Exited(Some(0)), "{}", finished.stderr);
            let parsed: Value = serde_json::from_str(finished.stdout.trim()).expect("json");
            let mut outputs = parsed.as_object().cloned().expect("object");
            outputs.insert("result".into(), parsed.clone());
            machine.succeed(&step.id, outputs, 0).expect("node");
        }
        machine.finish(0);
        assert_eq!(machine.output().and_then(|output| output.get("total")), Some(&json!(13.0)));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn write_workflow_file(root: &Path, definition: Value) -> Workflow {
        let workflow = flows::from_value(&definition).expect("workflow");
        let path = root.join(flows::workflow_path(&workflow.name));
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        std::fs::write(path, flows::to_file(&workflow)).expect("file");
        workflow
    }

    fn manual_run() -> RunOptions {
        RunOptions { trigger: RunTrigger::Manual, approvals: ApprovalChannel::Panel, chain: Vec::new(), timeout: Some(Duration::from_secs(120)), read_only: false, parent: None, run_id: None }
    }

    /// The simulated provider of the AI node `revisar`: its first answer
    /// has no branch, so Notia asks once to fix it; the second one chooses
    /// `alta`.
    fn simulated_provider(_: &NodeContext, config: &flows::AiNodeConfig, turn: &WorkflowNodeTurn, messages: Vec<BackendMessage>, _: Instant) -> Result<String, String> {
        assert_eq!((turn.workflow.as_str(), turn.node.as_str(), turn.chain.as_slice()), ("revisar_gasto", "revisar", ["revisar_gasto".to_string()].as_slice()));
        assert!(config.tools == ToolMode::None);
        let request = &messages[0].content;
        assert!(request.contains("El total es 13."), "the script's output reaches the prompt: {request}");
        assert!(request.contains("sumar: hecho"), "{request}");
        match messages.len() {
            1 => Ok("{\"nota\": \"gasto alto\"}".to_string()),
            3 => {
                assert!(messages[2].content.contains("$branch"), "{}", messages[2].content);
                Ok("```json\n{\"nota\": \"gasto alto\", \"$branch\": \"alta\"}\n```".to_string())
            }
            other => panic!("unexpected turn with {other} messages"),
        }
    }

    /// A whole run in the app with a simulated provider: a real script, an
    /// AI node that chooses a branch, the chosen branch's script runs and
    /// the other one is skipped; the run is stored.
    #[test]
    #[ignore = "needs Python 3 on the PC"]
    fn an_ai_node_between_scripts_chooses_the_branch_that_runs() {
        use crate::backend::agent_scripts::SaveRequest;
        use crate::backend::workflows::run::{NodeStatus, RunStatus};
        use crate::host::{AppContext, AppPaths, HostPorts};

        let base = std::env::temp_dir().join(format!("notia-workflow-branch-{}", Uuid::new_v4().simple()));
        let (root, data) = (base.join("biblioteca"), base.join("datos"));
        let folder = crate::agent_scripts::scripts_folder(&root);
        std::fs::create_dir_all(&folder).expect("scripts");
        // The library's database, as every library has it.
        std::fs::create_dir_all(root.join(".notia")).expect("database folder");
        std::fs::create_dir_all(&data).expect("data");
        let save = |arguments: Value| {
            let request = SaveRequest::from_arguments(&arguments).expect("request");
            std::fs::write(folder.join(format!("{}.py", request.name)), request.source()).expect("script");
        };
        save(json!({
            "name": "sumar", "description": "Suma.", "readOnly": true,
            "parameters": [{ "name": "numeros", "type": "array", "required": true }],
            "outputs": [{ "name": "total", "type": "number" }],
            "code": "import json, sys\nargs = json.load(sys.stdin)\nprint(json.dumps({'total': sum(args['numeros'])}))\n",
        }));
        for name in ["avisar", "archivar"] {
            save(json!({
                "name": name, "description": "Marca la rama.", "readOnly": true,
                "parameters": [],
                "outputs": [{ "name": "hecho", "type": "string" }],
                "code": format!("import json\nprint(json.dumps({{'hecho': '{name}'}}))\n"),
            }));
        }
        write_workflow_file(&root, json!({
            "version": 1, "name": "revisar_gasto",
            "inputs": [{ "name": "numeros", "type": "array", "required": true }],
            "outputs": [{ "name": "nota", "type": "string" }, { "name": "aviso", "type": "string" }, { "name": "archivo", "type": "string" }],
            "nodes": [
                { "id": "sumar", "script": "sumar", "position": { "x": 0, "y": 0 } },
                { "id": "revisar", "kind": "ai", "position": { "x": 300, "y": 0 }, "ai": {
                    "prompt": "El total es {{total}}. ¿Es un gasto alto?",
                    "inputs": [{ "name": "total", "type": "number", "required": true }],
                    "outputs": [{ "name": "nota", "type": "string" }],
                    "branches": ["alta", "baja"]
                } },
                { "id": "avisar", "script": "avisar", "position": { "x": 600, "y": 0 } },
                { "id": "archivar", "script": "archivar", "position": { "x": 600, "y": 200 } }
            ],
            "edges": [
                { "from": { "node": "$input", "port": "numeros" }, "to": { "node": "sumar", "port": "numeros" } },
                { "from": { "node": "sumar", "port": "total" }, "to": { "node": "revisar", "port": "total" } },
                { "from": { "node": "revisar", "port": "$branch:alta" }, "to": { "node": "avisar", "port": "$run" } },
                { "from": { "node": "revisar", "port": "$branch:baja" }, "to": { "node": "archivar", "port": "$run" } },
                { "from": { "node": "revisar", "port": "nota" }, "to": { "node": "$output", "port": "nota" } },
                { "from": { "node": "avisar", "port": "hecho" }, "to": { "node": "$output", "port": "aviso" } },
                { "from": { "node": "archivar", "port": "hecho" }, "to": { "node": "$output", "port": "archivo" } }
            ]
        }));
        let app = AppContext::new(AppPaths::new(Some(data), None), HostPorts::default());
        let registry = LibraryBindingRegistry::default();
        registry.register_desktop_root("lib-wf", &root).expect("binding");
        app.manage(registry);
        app.manage(crate::mobile_directory_picker::AndroidDirectoryPickerState::empty());
        app.manage(crate::agent_history::AgentHistoryState::default());
        app.manage(crate::agent_workspace::AgentWorkspaceState::prepared_for("lib-wf"));

        let finished = run_with(&app, "lib-wf", "revisar_gasto", &json!({ "numeros": [4, 9] }), manual_run(), simulated_provider).expect("run");
        let view = &finished.view;
        assert_eq!(view.status, RunStatus::Completed, "{:?} {:?}", view.error, view.nodes);
        let status = |id: &str| view.node(id).map(|node| node.status);
        assert_eq!([status("sumar"), status("revisar"), status("avisar"), status("archivar")], [Some(NodeStatus::Done), Some(NodeStatus::Done), Some(NodeStatus::Done), Some(NodeStatus::Skipped)]);
        assert_eq!(view.node("revisar").and_then(|node| node.branch.as_deref()), Some("alta"));
        let output = finished.output.expect("output");
        assert_eq!((output.get("nota"), output.get("aviso")), (Some(&json!("gasto alto")), Some(&json!("avisar"))));
        // An output of a skipped node: null, and named in skippedOutputs.
        assert_eq!(output.get("archivo"), Some(&Value::Null));
        assert_eq!(view.skipped_outputs, ["archivo"]);
        let stored = load_run(&app, "lib-wf", &view.id).expect("stored").expect("the run");
        assert_eq!((stored.status, stored.nodes.len()), (RunStatus::Completed, 4));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The real models on this PC: an AI node writes what to draw and the
    /// Image node draws it. `NOTIA_WORKFLOW_PROBE_DATA` is the app data
    /// folder that holds `image-models/` (for example
    /// `~/.local/share/com.gabriel.notia`); `NOTIA_WORKFLOW_PROBE_KEY` and
    /// `NOTIA_WORKFLOW_PROBE_MODEL` are the OpenCode Go key and model:
    /// `cargo test -p notia-app the_real_models_describe_and_draw -- --ignored --nocapture`.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    #[test]
    #[ignore = "needs the image models and an AI provider"]
    fn the_real_models_describe_and_draw() {
        use crate::backend::workflows::run::{NodeStatus, RunStatus};
        use crate::host::{AppPaths, HostPorts};
        let (Some(data), Ok(key), Ok(model)) = (std::env::var_os("NOTIA_WORKFLOW_PROBE_DATA"), std::env::var("NOTIA_WORKFLOW_PROBE_KEY"), std::env::var("NOTIA_WORKFLOW_PROBE_MODEL")) else {
            eprintln!("faltan NOTIA_WORKFLOW_PROBE_DATA, NOTIA_WORKFLOW_PROBE_KEY o NOTIA_WORKFLOW_PROBE_MODEL");
            return;
        };
        let app = crate::create_app(AppPaths::new(Some(PathBuf::from(data)), None), HostPorts::default());
        app.manage(crate::mobile_directory_picker::AndroidDirectoryPickerState::empty());
        assert!(crate::image_generation::unavailable_reason(&app).is_none(), "faltan sd-cli o los modelos de imágenes");
        let root = std::env::temp_dir().join(format!("notia-workflow-probe-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&root).expect("library");
        app.state::<LibraryBindingRegistry>().register_desktop_root("probe-lib", &root).expect("binding");
        app.state::<crate::backend_runtime::BackendRuntimeState>()
            .configure_from_library_config(&json!({ "ia": { "opencodeApiKey": key, "opencodeModel": model, "thinkingEnabled": false } }))
            .expect("provider");
        write_workflow_file(&root, json!({
            "version": 1, "name": "portada",
            "inputs": [{ "name": "tema", "type": "string", "required": true }],
            "outputs": [{ "name": "descripcion", "type": "string" }, { "name": "imagen", "type": "image" }],
            "nodes": [
                { "id": "describir", "kind": "ai", "position": { "x": 0, "y": 0 }, "ai": {
                    "prompt": "Escribí en una oración, en español, qué tiene que mostrar una ilustración sobre {{tema}}: objetos, luz y colores.",
                    "inputs": [{ "name": "tema", "type": "string", "required": true }],
                    "outputs": [{ "name": "descripcion", "type": "string" }]
                } },
                { "id": "dibujar", "kind": "image", "position": { "x": 300, "y": 0 }, "image": { "width": 512, "height": 512 } }
            ],
            "edges": [
                { "from": { "node": "$input", "port": "tema" }, "to": { "node": "describir", "port": "tema" } },
                { "from": { "node": "describir", "port": "descripcion" }, "to": { "node": "dibujar", "port": "prompt" } },
                { "from": { "node": "describir", "port": "descripcion" }, "to": { "node": "$output", "port": "descripcion" } },
                { "from": { "node": "dibujar", "port": "image" }, "to": { "node": "$output", "port": "imagen" } }
            ]
        }));
        let started = Instant::now();
        let finished = run(&app, "probe-lib", "portada", &json!({ "tema": "un faro en la costa al atardecer" }), manual_run()).expect("run");
        eprintln!("workflow: {:?} · {:?}", started.elapsed(), finished.output.as_ref().and_then(|output| output.get("descripcion")));
        assert_eq!(finished.view.status, RunStatus::Completed, "{:?} {:?}", finished.view.error, finished.view.nodes);
        assert!(finished.view.nodes.iter().all(|node| node.status == NodeStatus::Done));
        assert!(finished.output.as_ref().and_then(|output| output.get("descripcion")).and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty()));
        let [(name, png)] = finished.images.as_slice() else { panic!("one image: {}", finished.images.len()) };
        assert_eq!(name, "imagen");
        assert_eq!(image::load_from_memory(png).expect("png").width(), 512);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_telegram_button_answers_the_approval_it_names() {
        let (sender, receiver) = mpsc::channel();
        live().lock().expect("live").insert(
            "run-t".into(),
            LiveRun {
                library_id: "lib".into(),
                view: serde_json::from_value(json!({ "id": "run-t", "workflow": "w", "trigger": "action", "status": "running", "startedMs": 0, "nodes": [] })).expect("view"),
                control: RequestControl::new(None),
                approval: Some(PendingApproval { id: "ab12".into(), node: "n".into(), kind: ApprovalKind::Confirmation, title: "t".into(), detail: String::new(), options: Vec::new(), telegram: Some((5, 9)), sender }),
                approvals: ApprovalChannel::Telegram { chat_id: 5 },
            },
        );
        answer_from_telegram("wfrun:ab12:a");
        assert_eq!(receiver.try_recv().expect("answer").choice, AnswerChoice::ConfirmAll);
        answer_from_telegram("wfrun:otra:c");
        assert!(receiver.try_recv().is_err());
        assert!(answer_reply_from_telegram(5, 9, "mejor no"));
        assert_eq!(receiver.try_recv().expect("reply").choice, AnswerChoice::Propose);
        live().lock().expect("live").remove("run-t");
    }
}
