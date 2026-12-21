//! Workflows of the Task Manager: reusable templates of steps and decisions
//! that a task walks through.
//!
//! A template lives in the library's Task Manager settings; each task keeps
//! which template it follows, where it is and what happened. Everything here
//! is pure: validation, the walk (complete, decide, jump) and the Mermaid
//! diagram with what the panel can do. The interface only sends the node the
//! person touched.

use std::collections::{HashMap, HashSet};

use jiff::civil::DateTime;
use serde::{Deserialize, Serialize};

use crate::error::BackendError;

pub const MAX_TASK_WORKFLOWS: usize = 64;
pub const MAX_WORKFLOW_NODES: usize = 100;
pub const MAX_WORKFLOW_BRANCHES: usize = 12;
/// Events a task keeps; the oldest leave first.
pub const MAX_WORKFLOW_HISTORY: usize = 500;
const MAX_ID_CHARS: usize = 80;
const MAX_NAME_CHARS: usize = 120;
const MAX_LABEL_CHARS: usize = 200;
const MAX_BRANCH_CHARS: usize = 60;

// ---------------------------------------------------------------------------
// Templates
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskWorkflowNodeKind {
    /// One way out: its `next`, or the end.
    Step,
    /// Several ways out: its `branches`.
    Decision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowBranchDto {
    pub label: String,
    /// `None` ends the workflow.
    #[serde(default)]
    pub next: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowNodeDto {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: TaskWorkflowNodeKind,
    pub label: String,
    /// Next step of a `step`; `None` ends the workflow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<TaskWorkflowBranchDto>,
}

/// A reusable workflow. The JSON is the one of the Obsidian plugin, so its
/// templates are read as they are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowDto {
    /// Empty in a new template: it is derived from the name.
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// Empty: the first node.
    #[serde(default)]
    pub start: String,
    pub nodes: Vec<TaskWorkflowNodeDto>,
}

fn invalid(message: impl Into<String>) -> BackendError {
    BackendError::invalid_input(message)
}

fn clean(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_next(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|next| !next.is_empty()).map(str::to_string)
}

/// Node and template ids are stored inside one-line history entries.
fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_ID_CHARS
        && !value.chars().any(|c| c.is_control() || matches!(c, '|' | '"' | '\\' | '/'))
}

/// Id of a name: lowercase, without accents, words joined with «-».
pub fn workflow_slug(value: &str) -> String {
    let mut slug = String::new();
    for c in crate::task_board_plan::fold(value).chars() {
        if c.is_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.chars().take(MAX_ID_CHARS).collect::<String>().trim_matches('-').to_string()
}

impl TaskWorkflowDto {
    pub fn node(&self, id: &str) -> Option<&TaskWorkflowNodeDto> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Trims names, ids and references and fills the start; `taken` are the
    /// ids other templates use, for a template without one.
    pub fn normalized<'a>(&self, taken: impl IntoIterator<Item = &'a str>) -> Self {
        let name = clean(&self.name);
        let mut id = self.id.trim().to_string();
        if id.is_empty() {
            let taken = taken.into_iter().collect::<HashSet<_>>();
            let base = Some(workflow_slug(&name)).filter(|slug| !slug.is_empty()).unwrap_or_else(|| "workflow".to_string());
            id = base.clone();
            let mut suffix = 2;
            while taken.contains(id.as_str()) {
                id = format!("{base}-{suffix}");
                suffix += 1;
            }
        }
        let nodes = self
            .nodes
            .iter()
            .map(|node| TaskWorkflowNodeDto {
                id: node.id.trim().to_string(),
                kind: node.kind,
                label: clean(&node.label),
                next: if node.kind == TaskWorkflowNodeKind::Step { clean_next(&node.next) } else { None },
                branches: if node.kind == TaskWorkflowNodeKind::Decision {
                    node.branches
                        .iter()
                        .map(|branch| TaskWorkflowBranchDto { label: clean(&branch.label), next: clean_next(&branch.next) })
                        .collect()
                } else {
                    Vec::new()
                },
            })
            .collect::<Vec<_>>();
        let start = Some(self.start.trim().to_string())
            .filter(|start| !start.is_empty())
            .or_else(|| nodes.first().map(|node| node.id.clone()))
            .unwrap_or_default();
        Self { id, name, start, nodes }
    }

    /// Everything wrong with the template, in plain words.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if !valid_id(&self.id) {
            problems.push("El id del workflow no es válido.".to_string());
        }
        if self.name.trim().is_empty() || self.name.chars().count() > MAX_NAME_CHARS {
            problems.push(format!("El workflow necesita un nombre de hasta {MAX_NAME_CHARS} caracteres."));
        }
        if self.nodes.is_empty() {
            problems.push("Agregá al menos un paso.".to_string());
            return problems;
        }
        if self.nodes.len() > MAX_WORKFLOW_NODES {
            problems.push(format!("Un workflow tiene hasta {MAX_WORKFLOW_NODES} pasos."));
        }
        let mut ids = HashSet::new();
        for (index, node) in self.nodes.iter().enumerate() {
            let position = index + 1;
            if !valid_id(&node.id) {
                problems.push(format!("El id del paso {position} no es válido."));
            } else if !ids.insert(node.id.as_str()) {
                problems.push(format!("El id «{}» está repetido.", node.id));
            }
            if node.label.trim().is_empty() {
                problems.push(format!("Escribí qué se hace en el paso {position}."));
            } else if node.label.chars().count() > MAX_LABEL_CHARS {
                problems.push(format!("El texto del paso {position} supera los {MAX_LABEL_CHARS} caracteres."));
            }
        }
        let named = |node: &TaskWorkflowNodeDto| if node.label.trim().is_empty() { node.id.clone() } else { node.label.clone() };
        for node in &self.nodes {
            match node.kind {
                TaskWorkflowNodeKind::Step => {
                    if let Some(next) = node.next.as_deref().filter(|next| !ids.contains(next)) {
                        problems.push(format!("«{}» sigue en «{next}», que no existe.", named(node)));
                    }
                }
                TaskWorkflowNodeKind::Decision => {
                    if node.branches.is_empty() {
                        problems.push(format!("La decisión «{}» necesita al menos una rama.", named(node)));
                    }
                    if node.branches.len() > MAX_WORKFLOW_BRANCHES {
                        problems.push(format!("La decisión «{}» tiene más de {MAX_WORKFLOW_BRANCHES} ramas.", named(node)));
                    }
                    let mut labels = HashSet::new();
                    for branch in &node.branches {
                        let label = branch.label.trim();
                        if label.is_empty() || label.chars().count() > MAX_BRANCH_CHARS || label.chars().any(char::is_control) {
                            problems.push(format!(
                                "Cada rama de «{}» necesita un nombre de hasta {MAX_BRANCH_CHARS} caracteres.",
                                named(node)
                            ));
                        } else if !labels.insert(label) {
                            problems.push(format!("La rama «{label}» de «{}» está repetida.", named(node)));
                        }
                        if let Some(next) = branch.next.as_deref().filter(|next| !ids.contains(next)) {
                            problems.push(format!("La rama «{label}» de «{}» va a «{next}», que no existe.", named(node)));
                        }
                    }
                }
            }
        }
        if !ids.contains(self.start.as_str()) {
            problems.push("El paso inicial no existe.".to_string());
        }
        problems
    }

    pub fn validate(&self) -> Result<(), BackendError> {
        match self.problems().as_slice() {
            [] => Ok(()),
            problems => Err(invalid(problems.join(" "))),
        }
    }
}

pub fn validate_workflows(workflows: &[TaskWorkflowDto]) -> Result<(), BackendError> {
    if workflows.len() > MAX_TASK_WORKFLOWS {
        return Err(invalid(format!("Una biblioteca tiene hasta {MAX_TASK_WORKFLOWS} workflows.")));
    }
    let mut ids = HashSet::new();
    for workflow in workflows {
        workflow.validate()?;
        if !ids.insert(workflow.id.as_str()) {
            return Err(invalid("Hay workflows con el mismo id."));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// State of a task
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskWorkflowAction {
    Complete,
    Decision,
    Jump,
}

impl TaskWorkflowAction {
    fn key(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Decision => "decision",
            Self::Jump => "jump",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [Self::Complete, Self::Decision, Self::Jump].into_iter().find(|action| action.key() == key.trim())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowEventDto {
    pub node: String,
    pub action: TaskWorkflowAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub at_unix_ms: i64,
}

impl TaskWorkflowEventDto {
    /// One line of the ticket's frontmatter: `date|action|node|branch`.
    pub fn encode(&self) -> String {
        let at = jiff::Timestamp::from_millisecond(self.at_unix_ms).map(|at| at.to_string()).unwrap_or_default();
        format!("{at}|{}|{}|{}", self.action.key(), self.node, self.branch.as_deref().unwrap_or_default())
    }

    pub fn decode(line: &str) -> Option<Self> {
        let mut parts = line.splitn(4, '|').map(str::trim);
        let at = parts.next()?;
        let action = TaskWorkflowAction::from_key(parts.next()?)?;
        let node = parts.next().filter(|node| valid_id(node))?.to_string();
        let branch = parts.next().filter(|branch| !branch.is_empty()).map(str::to_string);
        let at_unix_ms = at.parse::<jiff::Timestamp>().map(|at| at.as_millisecond()).unwrap_or(0);
        Some(Self { node, action, branch, at_unix_ms })
    }
}

/// Where a task is in its workflow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowStateDto {
    pub workflow_id: String,
    /// `None` once the workflow ended.
    #[serde(default)]
    pub current: Option<String>,
    #[serde(default)]
    pub history: Vec<TaskWorkflowEventDto>,
}

impl TaskWorkflowStateDto {
    /// A task that starts `workflow`.
    pub fn start(workflow: &TaskWorkflowDto) -> Self {
        Self { workflow_id: workflow.id.clone(), current: Some(workflow.start.clone()), history: Vec::new() }
    }

    pub fn validate(&self) -> Result<(), BackendError> {
        let ids = std::iter::once(&self.workflow_id).chain(self.current.iter()).chain(self.history.iter().map(|event| &event.node));
        if ids.into_iter().any(|id| !valid_id(id)) || self.history.len() > MAX_WORKFLOW_HISTORY {
            return Err(invalid("El estado del workflow de la tarea no es válido."));
        }
        if self.history.iter().any(|event| {
            event.branch.as_deref().is_some_and(|branch| branch.chars().count() > MAX_LABEL_CHARS || branch.chars().any(char::is_control))
        }) {
            return Err(invalid("Una rama del historial del workflow no es válida."));
        }
        Ok(())
    }

    fn after(&self, current: Option<String>, node: &str, action: TaskWorkflowAction, branch: Option<String>, now_ms: i64) -> Self {
        let mut history = self.history.clone();
        history.push(TaskWorkflowEventDto { node: node.to_string(), action, branch, at_unix_ms: now_ms });
        let excess = history.len().saturating_sub(MAX_WORKFLOW_HISTORY);
        history.drain(..excess);
        Self { workflow_id: self.workflow_id.clone(), current, history }
    }
}

/// Steps really walked. The history is replayed keeping the active path and
/// cutting it on every step back (a jump or a new decision on a node already
/// walked), so going back leaves pending what came after. A jump ahead does
/// not complete the steps in between, and the current node is never done.
pub fn done_nodes(state: &TaskWorkflowStateDto) -> Vec<String> {
    let mut path: Vec<&str> = Vec::new();
    for event in &state.history {
        let known = path.iter().position(|node| *node == event.node);
        match (event.action, known) {
            (TaskWorkflowAction::Jump, Some(index)) => path.truncate(index),
            (TaskWorkflowAction::Jump, None) => {}
            (_, Some(index)) => path.truncate(index + 1),
            (_, None) => path.push(&event.node),
        }
    }
    if let Some(index) = state.current.as_deref().and_then(|current| path.iter().position(|node| *node == current)) {
        path.truncate(index);
    }
    path.into_iter().map(str::to_string).collect()
}

fn current_node<'a>(workflow: &'a TaskWorkflowDto, state: &TaskWorkflowStateDto) -> Result<&'a TaskWorkflowNodeDto, BackendError> {
    let current = state.current.as_deref().ok_or_else(|| invalid("El workflow de la tarea ya terminó."))?;
    workflow
        .node(current)
        .ok_or_else(|| invalid(format!("El paso actual («{current}») ya no está en el workflow: elegí otro paso para seguir.")))
}

/// Completes the current step, or takes `branch` of the current decision.
pub fn advance(
    workflow: &TaskWorkflowDto,
    state: &TaskWorkflowStateDto,
    branch: Option<&str>,
    now_ms: i64,
) -> Result<TaskWorkflowStateDto, BackendError> {
    let node = current_node(workflow, state)?;
    match node.kind {
        TaskWorkflowNodeKind::Step => Ok(state.after(node.next.clone(), &node.id, TaskWorkflowAction::Complete, None, now_ms)),
        TaskWorkflowNodeKind::Decision => {
            let wanted = branch.map(str::trim).unwrap_or_default();
            let fold = crate::task_board_plan::fold;
            let chosen = node
                .branches
                .iter()
                .find(|candidate| candidate.label == wanted)
                .or_else(|| node.branches.iter().find(|candidate| fold(&candidate.label) == fold(wanted)))
                .ok_or_else(|| {
                    let labels = node.branches.iter().map(|branch| format!("«{}»", branch.label)).collect::<Vec<_>>();
                    invalid(format!("Elegí una rama de «{}»: {}.", node.label, labels.join(", ")))
                })?;
            Ok(state.after(chosen.next.clone(), &node.id, TaskWorkflowAction::Decision, Some(chosen.label.clone()), now_ms))
        }
    }
}

/// What touching a node does from where the task is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NodeMove {
    Stay,
    Advance(Option<String>),
    Jump,
}

fn move_to(workflow: &TaskWorkflowDto, state: &TaskWorkflowStateDto, target: &str) -> NodeMove {
    let Some(current) = state.current.as_deref() else {
        return NodeMove::Jump;
    };
    if current == target {
        return NodeMove::Stay;
    }
    match workflow.node(current) {
        Some(node) if node.kind == TaskWorkflowNodeKind::Step && node.next.as_deref() == Some(target) => NodeMove::Advance(None),
        Some(node) if node.kind == TaskWorkflowNodeKind::Decision => node
            .branches
            .iter()
            .find(|branch| branch.next.as_deref() == Some(target))
            .map(|branch| NodeMove::Advance(Some(branch.label.clone())))
            .unwrap_or(NodeMove::Jump),
        _ => NodeMove::Jump,
    }
}

/// Takes the task to a node: the natural way when the current step leads
/// there, a jump otherwise. `None` when it is already there.
pub fn go_to(
    workflow: &TaskWorkflowDto,
    state: &TaskWorkflowStateDto,
    target: &str,
    now_ms: i64,
) -> Result<Option<TaskWorkflowStateDto>, BackendError> {
    let target = target.trim();
    if workflow.node(target).is_none() {
        return Err(invalid("Ese paso no está en el workflow."));
    }
    Ok(match move_to(workflow, state, target) {
        NodeMove::Stay => None,
        NodeMove::Advance(branch) => Some(advance(workflow, state, branch.as_deref(), now_ms)?),
        NodeMove::Jump => Some(state.after(Some(target.to_string()), target, TaskWorkflowAction::Jump, None, now_ms)),
    })
}

// ---------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskWorkflowStatus {
    /// The task follows no workflow.
    None,
    /// Its template was deleted.
    Missing,
    /// The step it is on is no longer in the template.
    Lost,
    Active,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskWorkflowNodeStatus {
    Done,
    Current,
    /// Where the current step leads.
    Next,
    Pending,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowNodeViewDto {
    pub id: String,
    /// Id of the node in the diagram.
    pub graph_id: String,
    pub label: String,
    pub kind: TaskWorkflowNodeKind,
    pub status: TaskWorkflowNodeStatus,
    /// What touching it does: «Completar el paso actual», «Elegir QA OK»…
    pub action_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowButtonDto {
    pub label: String,
    /// Branch of a decision; `None` completes the step.
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowHistoryRowDto {
    pub action: TaskWorkflowAction,
    pub title: String,
    pub detail: String,
    /// «19/10 14:05».
    pub when: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowOptionDto {
    pub id: String,
    pub name: String,
}

/// The workflow panel of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowViewDto {
    pub task_path: String,
    pub task_title: String,
    pub status: TaskWorkflowStatus,
    pub workflow_id: Option<String>,
    pub name: String,
    /// What to do, or what is wrong.
    pub message: String,
    pub current_label: Option<String>,
    /// Question of the current decision.
    pub question: Option<String>,
    pub graph: String,
    pub nodes: Vec<TaskWorkflowNodeViewDto>,
    pub actions: Vec<TaskWorkflowButtonDto>,
    /// Newest first.
    pub history: Vec<TaskWorkflowHistoryRowDto>,
    /// Templates it can be given.
    pub templates: Vec<TaskWorkflowOptionDto>,
}

/// Short form of a task's workflow, for its row and card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowChipDto {
    pub workflow_id: String,
    pub name: String,
    pub status: TaskWorkflowStatus,
    /// Step it is on, «Terminado» or what is wrong.
    pub step: String,
}

pub fn workflow_chip(workflows: &[TaskWorkflowDto], state: &TaskWorkflowStateDto) -> TaskWorkflowChipDto {
    let workflow = workflows.iter().find(|workflow| workflow.id == state.workflow_id);
    let (status, step) = status_of(workflow, state);
    TaskWorkflowChipDto {
        workflow_id: state.workflow_id.clone(),
        name: workflow.map(|workflow| workflow.name.clone()).unwrap_or_else(|| state.workflow_id.clone()),
        status,
        step,
    }
}

fn status_of(workflow: Option<&TaskWorkflowDto>, state: &TaskWorkflowStateDto) -> (TaskWorkflowStatus, String) {
    let Some(workflow) = workflow else {
        return (TaskWorkflowStatus::Missing, "Workflow eliminado".to_string());
    };
    match state.current.as_deref() {
        None => (TaskWorkflowStatus::Finished, "Terminado".to_string()),
        Some(current) => match workflow.node(current) {
            Some(node) => (TaskWorkflowStatus::Active, node.label.clone()),
            None => (TaskWorkflowStatus::Lost, "Paso eliminado".to_string()),
        },
    }
}

/// Text of a Mermaid label between quotes.
fn graph_label(text: &str) -> String {
    let mut label = String::with_capacity(text.len());
    for c in clean(text).chars() {
        match c {
            '#' => label.push_str("#35;"),
            '"' => label.push_str("#quot;"),
            '<' => label.push_str("#lt;"),
            '>' => label.push_str("#gt;"),
            '&' => label.push_str("#amp;"),
            '`' => label.push('\''),
            other => label.push(other),
        }
    }
    label
}

/// The template as a Mermaid flowchart. Nodes are `n0`, `n1`… so any id is
/// safe, and each one carries the class of its state; the interface colors
/// them with the theme's tokens.
pub fn workflow_graph(workflow: &TaskWorkflowDto, status_by_node: impl Fn(&str) -> TaskWorkflowNodeStatus) -> String {
    let graph_ids = workflow.nodes.iter().enumerate().map(|(index, node)| (node.id.as_str(), format!("n{index}"))).collect::<HashMap<_, _>>();
    let mut lines = vec!["flowchart TD".to_string()];
    for node in &workflow.nodes {
        let id = &graph_ids[node.id.as_str()];
        let label = graph_label(&node.label);
        let is_edge = node.id == workflow.start || node.next.is_none();
        lines.push(match node.kind {
            TaskWorkflowNodeKind::Decision => format!("  {id}{{\"{label}\"}}"),
            TaskWorkflowNodeKind::Step if is_edge => format!("  {id}([\"{label}\"])"),
            TaskWorkflowNodeKind::Step => format!("  {id}(\"{label}\")"),
        });
    }
    for node in &workflow.nodes {
        let id = &graph_ids[node.id.as_str()];
        if let Some(next) = node.next.as_deref().and_then(|next| graph_ids.get(next)) {
            lines.push(format!("  {id} --> {next}"));
        }
        for branch in &node.branches {
            if let Some(next) = branch.next.as_deref().and_then(|next| graph_ids.get(next)) {
                lines.push(format!("  {id} -->|\"{}\"| {next}", graph_label(&branch.label)));
            }
        }
    }
    for (status, class) in [
        (TaskWorkflowNodeStatus::Done, "done"),
        (TaskWorkflowNodeStatus::Current, "current"),
        (TaskWorkflowNodeStatus::Next, "next"),
        (TaskWorkflowNodeStatus::Pending, "pending"),
    ] {
        let nodes = workflow
            .nodes
            .iter()
            .filter(|node| status_by_node(&node.id) == status)
            .map(|node| graph_ids[node.id.as_str()].clone())
            .collect::<Vec<_>>();
        lines.push(format!("  classDef {class} stroke-width:2px"));
        if !nodes.is_empty() {
            lines.push(format!("  class {} {class}", nodes.join(",")));
        }
    }
    lines.join("\n")
}

/// What the editor shows for the template being edited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorkflowPreviewDto {
    /// Why it cannot be saved yet; empty, it can.
    pub problems: Vec<String>,
    pub graph: String,
}

pub fn workflow_preview(workflow: &TaskWorkflowDto) -> TaskWorkflowPreviewDto {
    let workflow = workflow.normalized([]);
    TaskWorkflowPreviewDto { problems: workflow.problems(), graph: workflow_graph(&workflow, |_| TaskWorkflowNodeStatus::Pending) }
}

/// «19/10 14:05», in the local time `local_time_of` gives.
fn event_time(at_unix_ms: i64, local_time_of: &dyn Fn(i64) -> DateTime) -> String {
    if at_unix_ms <= 0 {
        return String::new();
    }
    let at = local_time_of(at_unix_ms);
    format!("{:02}/{:02} {:02}:{:02}", at.day(), at.month(), at.hour(), at.minute())
}

pub fn workflow_view(
    workflows: &[TaskWorkflowDto],
    state: Option<&TaskWorkflowStateDto>,
    task_path: &str,
    task_title: &str,
    local_time_of: &dyn Fn(i64) -> DateTime,
) -> TaskWorkflowViewDto {
    let mut view = TaskWorkflowViewDto {
        task_path: task_path.to_string(),
        task_title: task_title.to_string(),
        status: TaskWorkflowStatus::None,
        workflow_id: None,
        name: String::new(),
        message: String::new(),
        current_label: None,
        question: None,
        graph: String::new(),
        nodes: Vec::new(),
        actions: Vec::new(),
        history: Vec::new(),
        templates: workflows
            .iter()
            .map(|workflow| TaskWorkflowOptionDto { id: workflow.id.clone(), name: workflow.name.clone() })
            .collect(),
    };
    let Some(state) = state else {
        view.message = if workflows.is_empty() {
            "Todavía no hay workflows. Creá uno desde Workflows, en la Tabla.".to_string()
        } else {
            "Elegí el workflow que sigue esta tarea.".to_string()
        };
        return view;
    };
    let workflow = workflows.iter().find(|workflow| workflow.id == state.workflow_id);
    let (status, step) = status_of(workflow, state);
    view.status = status;
    view.workflow_id = Some(state.workflow_id.clone());
    view.history = state
        .history
        .iter()
        .rev()
        .map(|event| TaskWorkflowHistoryRowDto {
            action: event.action,
            title: workflow
                .and_then(|workflow| workflow.node(&event.node))
                .map(|node| node.label.clone())
                .unwrap_or_else(|| event.node.clone()),
            detail: match event.action {
                TaskWorkflowAction::Complete => "Paso completado".to_string(),
                TaskWorkflowAction::Decision => format!("Rama elegida: {}", event.branch.as_deref().unwrap_or("sin nombre")),
                TaskWorkflowAction::Jump => "Salto manual".to_string(),
            },
            when: event_time(event.at_unix_ms, local_time_of),
        })
        .collect();
    let Some(workflow) = workflow else {
        view.name = state.workflow_id.clone();
        view.message = "El workflow de esta tarea ya no existe. Podés quitarlo o elegir otro.".to_string();
        return view;
    };
    view.name = workflow.name.clone();
    let done = done_nodes(state);
    let node_status = |id: &str| {
        if state.current.as_deref() == Some(id) {
            TaskWorkflowNodeStatus::Current
        } else if state.current.is_some() && matches!(move_to(workflow, state, id), NodeMove::Advance(_)) {
            TaskWorkflowNodeStatus::Next
        } else if done.iter().any(|node| node == id) {
            TaskWorkflowNodeStatus::Done
        } else {
            TaskWorkflowNodeStatus::Pending
        }
    };
    view.graph = workflow_graph(workflow, node_status);
    view.nodes = workflow
        .nodes
        .iter()
        .enumerate()
        .map(|(index, node)| TaskWorkflowNodeViewDto {
            id: node.id.clone(),
            graph_id: format!("n{index}"),
            label: node.label.clone(),
            kind: node.kind,
            status: node_status(&node.id),
            action_label: match move_to(workflow, state, &node.id) {
                NodeMove::Stay => "Paso actual".to_string(),
                NodeMove::Advance(None) => "Completar el paso actual".to_string(),
                NodeMove::Advance(Some(branch)) => format!("Elegir «{branch}»"),
                NodeMove::Jump => "Saltar a este paso".to_string(),
            },
        })
        .collect();
    match status {
        TaskWorkflowStatus::Finished => view.message = "Workflow terminado.".to_string(),
        TaskWorkflowStatus::Lost => {
            view.message = "El paso en el que estaba la tarea ya no está en el workflow. Elegí en qué paso sigue.".to_string();
        }
        _ => {
            view.current_label = Some(step);
            if let Some(node) = state.current.as_deref().and_then(|current| workflow.node(current)) {
                if node.kind == TaskWorkflowNodeKind::Decision {
                    view.question = Some(node.label.clone());
                    view.message = "Tocá el paso al que lleva la rama para decidir. Cualquier otro paso es un salto manual.".to_string();
                    view.actions = node
                        .branches
                        .iter()
                        .map(|branch| TaskWorkflowButtonDto { label: branch.label.clone(), branch: Some(branch.label.clone()) })
                        .collect();
                } else {
                    view.message = "Tocá el paso siguiente para completar el actual. Cualquier otro paso es un salto manual.".to_string();
                    view.actions = vec![TaskWorkflowButtonDto { label: format!("Completar: {}", node.label), branch: None }];
                }
            }
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(ms: i64) -> DateTime {
        jiff::Timestamp::from_millisecond(ms).unwrap().to_zoned(jiff::tz::TimeZone::UTC).datetime()
    }

    #[test]
    fn the_editor_sees_the_diagram_and_what_is_missing() {
        let preview = workflow_preview(&TaskWorkflowDto { id: String::new(), name: " ".into(), start: String::new(), nodes: Vec::new() });
        assert_eq!(preview.problems, ["El workflow necesita un nombre de hasta 120 caracteres.", "Agregá al menos un paso."]);
        let mut template = workflow();
        template.id.clear();
        let preview = workflow_preview(&template);
        assert!(preview.problems.is_empty() && preview.graph.contains("n0"), "{preview:?}");
    }

    fn step(id: &str, next: Option<&str>) -> TaskWorkflowNodeDto {
        TaskWorkflowNodeDto {
            id: id.into(),
            kind: TaskWorkflowNodeKind::Step,
            label: format!("Paso {id}"),
            next: next.map(str::to_string),
            branches: Vec::new(),
        }
    }

    fn decision(id: &str, branches: &[(&str, Option<&str>)]) -> TaskWorkflowNodeDto {
        TaskWorkflowNodeDto {
            id: id.into(),
            kind: TaskWorkflowNodeKind::Decision,
            label: format!("¿{id}?"),
            next: None,
            branches: branches
                .iter()
                .map(|(label, next)| TaskWorkflowBranchDto { label: label.to_string(), next: next.map(str::to_string) })
                .collect(),
        }
    }

    /// dev → pr → review → (Aprobado: release | Rechazado: dev) → fin
    fn workflow() -> TaskWorkflowDto {
        TaskWorkflowDto {
            id: "ticket".into(),
            name: "Ticket".into(),
            start: "dev".into(),
            nodes: vec![
                step("dev", Some("pr")),
                step("pr", Some("review")),
                decision("review", &[("Aprobado", Some("release")), ("Rechazado", Some("dev"))]),
                step("release", None),
            ],
        }
    }

    fn walk(targets: &[&str]) -> TaskWorkflowStateDto {
        let workflow = workflow();
        targets.iter().enumerate().fold(TaskWorkflowStateDto::start(&workflow), |state, (index, target)| {
            go_to(&workflow, &state, target, index as i64 + 1).unwrap().unwrap_or(state)
        })
    }

    #[test]
    fn a_template_says_everything_that_is_wrong_with_it() {
        assert!(workflow().problems().is_empty());
        let mut broken = workflow();
        broken.start = "nada".into();
        broken.nodes[0].next = Some("fantasma".into());
        broken.nodes[2].branches[1].label = "Aprobado".into();
        broken.nodes[3].label = " ".into();
        let problems = broken.problems().join("\n");
        for expected in ["inicial", "fantasma", "repetida", "paso 4"] {
            assert!(problems.contains(expected), "{expected}: {problems}");
        }
        let empty = TaskWorkflowDto { id: "x".into(), name: "X".into(), start: String::new(), nodes: Vec::new() };
        assert!(empty.validate().is_err());
        let mut branchless = workflow();
        branchless.nodes[2].branches.clear();
        assert!(branchless.validate().is_err());
    }

    #[test]
    fn a_new_template_gets_an_id_no_other_uses_and_starts_at_its_first_step() {
        let draft = TaskWorkflowDto {
            id: String::new(),
            name: "  Ciclo de  vida (Acme) ".into(),
            start: String::new(),
            nodes: vec![step(" uno ", Some(" ")), decision("dos", &[(" Sí ", Some("uno "))])],
        };
        let saved = draft.normalized(["ciclo-de-vida-acme"]);
        assert_eq!((saved.id.as_str(), saved.name.as_str(), saved.start.as_str()), ("ciclo-de-vida-acme-2", "Ciclo de vida (Acme)", "uno"));
        assert_eq!(saved.nodes[0].next, None);
        assert_eq!(saved.nodes[1].branches[0], TaskWorkflowBranchDto { label: "Sí".into(), next: Some("uno".into()) });
        assert!(saved.validate().is_ok());
    }

    #[test]
    fn touching_the_next_step_completes_and_touching_a_branch_target_decides() {
        let state = walk(&["pr", "review", "release"]);
        assert_eq!(state.current.as_deref(), Some("release"));
        assert_eq!(done_nodes(&state), ["dev", "pr", "review"]);
        assert_eq!(state.history[0].action, TaskWorkflowAction::Complete);
        assert_eq!((state.history[2].action, state.history[2].branch.as_deref()), (TaskWorkflowAction::Decision, Some("Aprobado")));
        let ended = advance(&workflow(), &state, None, 9).unwrap();
        assert_eq!(ended.current, None);
        assert_eq!(done_nodes(&ended), ["dev", "pr", "review", "release"]);
        assert!(advance(&workflow(), &ended, None, 10).is_err());
        assert_eq!(go_to(&workflow(), &state, "release", 10).unwrap(), None);
        assert!(go_to(&workflow(), &state, "otro", 10).is_err());
    }

    #[test]
    fn going_back_leaves_pending_what_came_after() {
        // A rejected review takes the task back to development.
        let rejected = walk(&["pr", "review", "dev"]);
        assert_eq!(rejected.current.as_deref(), Some("dev"));
        assert!(done_nodes(&rejected).is_empty());
        // And walking again keeps a single path.
        let again = walk(&["pr", "review", "dev", "pr"]);
        assert_eq!(done_nodes(&again), ["dev"]);
        // A jump ahead does not complete the steps in between.
        let ahead = walk(&["release"]);
        assert_eq!(ahead.history[0].action, TaskWorkflowAction::Jump);
        assert!(done_nodes(&ahead).is_empty());
        // A jump back cuts the path at the target.
        let back = walk(&["pr", "review", "release", "pr"]);
        assert_eq!(done_nodes(&back), ["dev"]);
    }

    #[test]
    fn a_decision_needs_one_of_its_branches() {
        let state = walk(&["pr", "review"]);
        let error = advance(&workflow(), &state, Some("Quizás"), 5).unwrap_err();
        assert!(error.message.contains("«Aprobado», «Rechazado»"), "{}", error.message);
        assert_eq!(advance(&workflow(), &state, Some("rechazado"), 5).unwrap().current.as_deref(), Some("dev"));
    }

    #[test]
    fn history_entries_survive_the_frontmatter() {
        let event = TaskWorkflowEventDto {
            node: "review".into(),
            action: TaskWorkflowAction::Decision,
            branch: Some("Sí | no, \"quizás\"".into()),
            at_unix_ms: 1_766_000_000_123,
        };
        assert_eq!(TaskWorkflowEventDto::decode(&event.encode()), Some(event));
        let plain = TaskWorkflowEventDto { node: "dev".into(), action: TaskWorkflowAction::Complete, branch: None, at_unix_ms: 1_000 };
        assert_eq!(plain.encode(), "1970-01-01T00:00:01Z|complete|dev|");
        assert_eq!(TaskWorkflowEventDto::decode(&plain.encode()), Some(plain));
        assert_eq!(TaskWorkflowEventDto::decode("cualquier cosa"), None);
    }

    #[test]
    fn the_diagram_marks_each_state_and_escapes_the_labels() {
        let mut template = workflow();
        template.nodes[0].label = "Crear branch {FEATURE|FIX} \"x\" <b> #1".into();
        let state = walk(&["pr", "review"]);
        let view = workflow_view(&[template], Some(&state), "t.md", "Tarea", &utc);
        assert_eq!(view.status, TaskWorkflowStatus::Active);
        assert!(view.graph.starts_with("flowchart TD\n  n0([\"Crear branch {FEATURE|FIX} #quot;x#quot; #lt;b#gt; #35;1\"])"), "{}", view.graph);
        assert!(view.graph.contains("  n2{\"¿review?\"}"));
        assert!(view.graph.contains("  n2 -->|\"Rechazado\"| n0"));
        assert!(view.graph.contains("  class n2 current"));
        assert!(view.graph.contains("  class n0,n3 next"));
        assert!(view.graph.contains("  class n1 done"));
        assert_eq!(view.question.as_deref(), Some("¿review?"));
        assert_eq!(view.actions.iter().map(|action| action.label.as_str()).collect::<Vec<_>>(), ["Aprobado", "Rechazado"]);
        assert_eq!(view.nodes[3].action_label, "Elegir «Aprobado»");
        assert_eq!(view.history[0].title, "Paso pr");
        assert_eq!(view.history[0].when, "01/01 00:00");
    }

    #[test]
    fn a_task_without_a_template_or_a_step_says_so() {
        let state = walk(&["pr"]);
        let missing = workflow_view(&[], Some(&state), "t.md", "Tarea", &utc);
        assert_eq!((missing.status, missing.actions.len()), (TaskWorkflowStatus::Missing, 0));
        assert_eq!(missing.history.len(), 1);
        let mut edited = workflow();
        edited.nodes[0].next = Some("review".into());
        edited.nodes.remove(1);
        let lost = workflow_view(&[edited.clone()], Some(&state), "t.md", "Tarea", &utc);
        assert_eq!(lost.status, TaskWorkflowStatus::Lost);
        assert!(lost.actions.is_empty());
        assert!(go_to(&edited, &state, "review", 3).unwrap().is_some());
        let none = workflow_view(&[workflow()], None, "t.md", "Tarea", &utc);
        assert_eq!((none.status, none.templates.len()), (TaskWorkflowStatus::None, 1));
        assert_eq!(workflow_chip(&[workflow()], &state).step, "Paso pr");
    }
}
