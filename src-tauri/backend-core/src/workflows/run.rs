//! A workflow run as a pure state machine: the adapter asks for the next
//! node, runs it and reports how it ended; the machine passes the data
//! along the wires, skips the nodes of a branch that was not chosen, ends
//! the run when a node fails or an AI node stops it, and builds the
//! workflow's output. What it shows (`RunView`) keeps each value trimmed,
//! for the panel, the agent and the stored runs.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::plan::{self, Source};
use super::validate::{NodePorts, PortKind, Validation};
use super::{NodeKind, Workflow, BRANCH_PREFIX, INPUT_NODE, MAX_VALUE_BYTES, OUTPUT_NODE, RUN_PORT};
use crate::agent_scripts::ParameterKind;
use crate::error::BackendError;

/// Characters of each value a view keeps.
const VIEW_VALUE_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Running,
    Completed,
    Failed,
    /// An AI node stopped it on purpose.
    Stopped,
    Cancelled,
}

impl RunStatus {
    pub fn id(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "Corriendo",
            Self::Completed => "Terminado",
            Self::Failed => "Falló",
            Self::Stopped => "Detenido",
            Self::Cancelled => "Cancelado",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeStatus {
    Pending,
    Running,
    Done,
    Skipped,
    Failed,
}

/// Who ran the workflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunTrigger {
    /// The agent, from a chat of the app or Telegram.
    Chat,
    /// An AI action.
    Action,
    /// An AI task.
    Task,
    /// The person, from the panel.
    Manual,
}

impl RunTrigger {
    pub fn id(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Action => "action",
            Self::Task => "task",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeRun {
    pub id: String,
    pub status: NodeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
    /// Its outputs, each value trimmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The branch an AI node chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Why an AI node stopped the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    /// Why it was skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

/// A run as the panel, the agent and the history see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunView {
    pub id: String,
    pub workflow: String,
    pub trigger: RunTrigger,
    pub status: RunStatus,
    pub started_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
    pub nodes: Vec<NodeRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_outputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
}

impl RunView {
    pub fn node(&self, id: &str) -> Option<&NodeRun> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn finished(&self) -> bool {
        self.status != RunStatus::Running
    }
}

/// The next node to run, with its arguments by input.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeStep {
    pub id: String,
    pub kind: NodeKind,
    pub arguments: Map<String, Value>,
    pub ports: NodePorts,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    Node(NodeStep),
    /// Every node ran or was skipped, or the run ended.
    Finished,
}

#[derive(Debug)]
pub struct RunMachine {
    workflow: Workflow,
    ports: BTreeMap<String, NodePorts>,
    order: Vec<String>,
    cursor: usize,
    inputs: Map<String, Value>,
    outputs: HashMap<String, Map<String, Value>>,
    branches: HashMap<String, String>,
    /// The workflow's output, whole.
    output: Option<Map<String, Value>>,
    view: RunView,
}

/// A value checked against the type of the input it goes into: a text
/// takes anything as JSON; an integer goes into a number.
pub fn coerce(value: Value, kind: PortKind) -> Result<Value, String> {
    match kind {
        PortKind::Any | PortKind::Control => Ok(value),
        PortKind::Typed(ParameterKind::String) => Ok(match value {
            Value::String(_) => value,
            other => Value::String(serde_json::to_string(&other).unwrap_or_default()),
        }),
        PortKind::Typed(kind) if kind.accepts(&value) => Ok(value),
        PortKind::Typed(kind) => Err(format!("esperaba {} y recibió {}", kind.id(), json_kind(&value))),
    }
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// A value as a view keeps it: whole while it is short, else the start of
/// its JSON.
pub fn trimmed(value: &Value) -> Value {
    let text = match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    };
    if text.chars().count() <= VIEW_VALUE_CHARS {
        return value.clone();
    }
    Value::String(format!("{}… (recortado)", text.chars().take(VIEW_VALUE_CHARS).collect::<String>()))
}

fn trimmed_map(values: &Map<String, Value>) -> Map<String, Value> {
    values.iter().map(|(name, value)| (name.clone(), trimmed(value))).collect()
}

fn too_big(value: &Value) -> bool {
    serde_json::to_vec(value).map_or(true, |bytes| bytes.len() > MAX_VALUE_BYTES)
}

impl RunMachine {
    /// Starts a run of a valid workflow with the inputs whoever runs it
    /// sends; they must have every required input, of its type.
    pub fn start(id: &str, workflow: Workflow, validation: &Validation, inputs: &Value, trigger: RunTrigger, now_ms: i64) -> Result<Self, BackendError> {
        if !validation.valid {
            let detail = validation.first_error().unwrap_or_default();
            return Err(BackendError::invalid_input(format!("El workflow {} tiene errores y no se puede correr: {detail}", workflow.name)));
        }
        let given = match inputs {
            Value::Null => Map::new(),
            Value::Object(object) => object.clone(),
            Value::String(text) => serde_json::from_str::<Map<String, Value>>(text).map_err(|_| BackendError::invalid_input("inputs tiene que ser un objeto JSON."))?,
            _ => return Err(BackendError::invalid_input("inputs tiene que ser un objeto JSON.")),
        };
        let mut checked = Map::new();
        let mut missing = Vec::new();
        for input in &workflow.inputs {
            match given.get(&input.name).filter(|value| !value.is_null()) {
                Some(value) => {
                    let value = coerce(value.clone(), PortKind::Typed(input.kind)).map_err(|error| BackendError::invalid_input(format!("La entrada {}: {error}.", input.name)))?;
                    checked.insert(input.name.clone(), value);
                }
                None if input.required => missing.push(input.name.as_str()),
                None => {}
            }
        }
        if !missing.is_empty() {
            return Err(BackendError::invalid_input(format!("Al workflow {} le faltan entradas: {}.", workflow.name, missing.join(", "))));
        }
        let view = RunView {
            id: id.to_string(),
            workflow: workflow.name.clone(),
            trigger,
            status: RunStatus::Running,
            started_ms: now_ms,
            finished_ms: None,
            nodes: validation.order.iter().map(|node| NodeRun { id: node.clone(), status: NodeStatus::Pending, started_ms: None, finished_ms: None, outputs: None, error: None, branch: None, stopped: None, skipped: None }).collect(),
            output: None,
            skipped_outputs: Vec::new(),
            error: None,
            stop_reason: None,
        };
        Ok(Self {
            ports: validation.ports.clone(),
            order: validation.order.clone(),
            workflow,
            cursor: 0,
            inputs: checked,
            outputs: HashMap::new(),
            branches: HashMap::new(),
            output: None,
            view,
        })
    }

    pub fn view(&self) -> &RunView {
        &self.view
    }

    pub fn workflow(&self) -> &Workflow {
        &self.workflow
    }

    /// The workflow's output, whole, once it completed.
    pub fn output(&self) -> Option<&Map<String, Value>> {
        self.output.as_ref()
    }

    /// The whole outputs of a node that ran.
    pub fn node_outputs(&self, id: &str) -> Option<&Map<String, Value>> {
        self.outputs.get(id)
    }

    fn node_run(&mut self, id: &str) -> &mut NodeRun {
        self.view.nodes.iter_mut().find(|node| node.id == id).expect("node of the run")
    }

    fn status_of(&self, id: &str) -> Option<NodeStatus> {
        self.view.node(id).map(|node| node.status)
    }

    /// The value a wire brings, or `None` when its node did not give one.
    fn wired_value(&self, from: &super::PortRef) -> Option<Value> {
        if from.node == INPUT_NODE {
            return self.inputs.get(&from.port).cloned();
        }
        self.outputs.get(&from.node).and_then(|outputs| outputs.get(&from.port)).cloned().filter(|value| !value.is_null())
    }

    /// Whether the `$run` wires of a node let it run: none, or at least
    /// one branch chosen.
    fn runs(&self, sources: &[Source]) -> bool {
        sources.is_empty()
            || sources.iter().any(|source| match source {
                Source::Wire(from) => from.port.strip_prefix(BRANCH_PREFIX).is_some_and(|branch| {
                    self.status_of(&from.node) == Some(NodeStatus::Done) && self.branches.get(&from.node).is_some_and(|chosen| chosen == branch)
                }),
                Source::Fixed(_) => false,
            })
    }

    /// The next node to run, skipping the ones that may not run; it is
    /// marked running.
    pub fn next(&mut self, now_ms: i64) -> Next {
        while self.view.status == RunStatus::Running && self.cursor < self.order.len() {
            let id = self.order[self.cursor].clone();
            self.cursor += 1;
            let ports = self.ports.get(&id).cloned().unwrap_or_default();
            let mut sources = plan::sources(&self.workflow, &id);
            if !self.runs(&sources.remove(RUN_PORT).unwrap_or_default()) {
                self.skip(&id, "Su rama no fue elegida.", now_ms);
                continue;
            }
            let mut arguments = Map::new();
            let mut skipped = None;
            let mut failed = None;
            for input in ports.inputs.iter().filter(|input| input.port_kind != PortKind::Control) {
                let value = match sources.get(&input.name).and_then(|sources| sources.first()) {
                    Some(Source::Wire(from)) => match self.wired_value(from) {
                        Some(value) => value,
                        None if input.required && self.status_of(&from.node) == Some(NodeStatus::Skipped) => {
                            skipped = Some(format!("La entrada requerida {} viene de un nodo omitido.", input.name));
                            break;
                        }
                        None if input.required => {
                            failed = Some(format!("La entrada requerida {} no recibió un valor de {}.{}.", input.name, from.node, from.port));
                            break;
                        }
                        None => continue,
                    },
                    Some(Source::Fixed(value)) => value.clone(),
                    None => continue,
                };
                match coerce(value, input.port_kind) {
                    Ok(value) => {
                        arguments.insert(input.name.clone(), value);
                    }
                    Err(error) => {
                        failed = Some(format!("La entrada {} {error}.", input.name));
                        break;
                    }
                }
            }
            if let Some(reason) = skipped {
                self.skip(&id, &reason, now_ms);
                continue;
            }
            let kind = self.workflow.node(&id).map(|node| node.kind).unwrap_or_default();
            let run = self.node_run(&id);
            run.status = NodeStatus::Running;
            run.started_ms = Some(now_ms);
            if let Some(error) = failed {
                self.fail(&id, &error, now_ms);
                return Next::Finished;
            }
            return Next::Node(NodeStep { id, kind, arguments, ports });
        }
        Next::Finished
    }

    fn skip(&mut self, id: &str, reason: &str, now_ms: i64) {
        let run = self.node_run(id);
        run.status = NodeStatus::Skipped;
        run.finished_ms = Some(now_ms);
        run.skipped = Some(reason.to_string());
    }

    /// The branch an AI node chose; it must be one of its own.
    pub fn choose_branch(&mut self, id: &str, branch: &str) -> Result<(), String> {
        let known = self.workflow.node(id).and_then(|node| node.ai.as_ref()).is_some_and(|ai| ai.branches.iter().any(|own| own == branch));
        if !known {
            return Err(format!("La rama «{branch}» no es una de las del nodo."));
        }
        self.branches.insert(id.to_string(), branch.to_string());
        self.node_run(id).branch = Some(branch.to_string());
        Ok(())
    }

    /// A node ended well with these outputs; none may weigh more than
    /// [`MAX_VALUE_BYTES`].
    pub fn succeed(&mut self, id: &str, outputs: Map<String, Value>, now_ms: i64) -> Result<(), String> {
        if let Some((name, _)) = outputs.iter().find(|(_, value)| too_big(value)) {
            let error = format!("La salida {name} pasa de {} MiB: hacé que el script escriba lo largo a un archivo y pase la ruta.", MAX_VALUE_BYTES / (1024 * 1024));
            self.fail(id, &error, now_ms);
            return Err(error);
        }
        let run = self.node_run(id);
        run.status = NodeStatus::Done;
        run.finished_ms = Some(now_ms);
        run.outputs = Some(trimmed_map(&outputs));
        self.outputs.insert(id.to_string(), outputs);
        Ok(())
    }

    /// A node failed: the run ends failed.
    pub fn fail(&mut self, id: &str, error: &str, now_ms: i64) {
        let run = self.node_run(id);
        run.status = NodeStatus::Failed;
        run.finished_ms = Some(now_ms);
        run.error = Some(error.to_string());
        self.view.status = RunStatus::Failed;
        self.view.error = Some(format!("{id}: {error}"));
        self.view.finished_ms = Some(now_ms);
    }

    /// An AI node stopped the run on purpose: it ends stopped, not failed,
    /// and the nodes left are skipped.
    pub fn stop(&mut self, id: &str, reason: &str, outputs: Map<String, Value>, now_ms: i64) {
        let run = self.node_run(id);
        run.status = NodeStatus::Done;
        run.finished_ms = Some(now_ms);
        run.stopped = Some(reason.to_string());
        run.outputs = Some(trimmed_map(&outputs));
        self.outputs.insert(id.to_string(), outputs);
        self.end_pending("El workflow se detuvo antes.", now_ms);
        self.view.status = RunStatus::Stopped;
        self.view.stop_reason = Some(reason.to_string());
        self.view.finished_ms = Some(now_ms);
    }

    /// Cancelled (by the person, or its time ran out: `reason`).
    pub fn cancel(&mut self, reason: Option<&str>, now_ms: i64) {
        if self.view.finished() {
            return;
        }
        if let Some(run) = self.view.nodes.iter_mut().find(|node| node.status == NodeStatus::Running) {
            run.status = NodeStatus::Failed;
            run.finished_ms = Some(now_ms);
            run.error = Some(reason.unwrap_or("Cancelado.").to_string());
        }
        self.end_pending("El workflow se canceló antes.", now_ms);
        match reason {
            Some(reason) => {
                self.view.status = RunStatus::Failed;
                self.view.error = Some(reason.to_string());
            }
            None => self.view.status = RunStatus::Cancelled,
        }
        self.view.finished_ms = Some(now_ms);
    }

    fn end_pending(&mut self, reason: &str, now_ms: i64) {
        for run in self.view.nodes.iter_mut().filter(|node| node.status == NodeStatus::Pending) {
            run.status = NodeStatus::Skipped;
            run.finished_ms = Some(now_ms);
            run.skipped = Some(reason.to_string());
        }
    }

    /// After the last node: builds the workflow's output. One that comes
    /// from a skipped node is `null` and listed as skipped.
    pub fn finish(&mut self, now_ms: i64) {
        if self.view.finished() {
            return;
        }
        let mut output = Map::new();
        let mut skipped = Vec::new();
        let sources = plan::sources(&self.workflow, OUTPUT_NODE);
        let ports = self.ports.get(OUTPUT_NODE).cloned().unwrap_or_default();
        for port in &ports.inputs {
            let value = match sources.get(&port.name).and_then(|sources| sources.first()) {
                Some(Source::Wire(from)) => self.wired_value(from),
                _ => None,
            };
            match value {
                Some(value) => match coerce(value, port.port_kind) {
                    Ok(value) => {
                        output.insert(port.name.clone(), value);
                    }
                    Err(error) => {
                        self.view.status = RunStatus::Failed;
                        self.view.error = Some(format!("La salida {} del workflow {error}.", port.name));
                        self.view.finished_ms = Some(now_ms);
                        return;
                    }
                },
                None => {
                    skipped.push(port.name.clone());
                    output.insert(port.name.clone(), Value::Null);
                }
            }
        }
        self.view.output = Some(Value::Object(trimmed_map(&output)));
        self.view.skipped_outputs = skipped;
        self.view.status = RunStatus::Completed;
        self.view.finished_ms = Some(now_ms);
        self.output = Some(output);
    }

    /// What the AI node reads of the run so far: the nodes that ran, with
    /// a summary of their outputs, the branches chosen and the skipped ones.
    pub fn state_summary(&self) -> String {
        let lines = self
            .view
            .nodes
            .iter()
            .filter(|node| matches!(node.status, NodeStatus::Done | NodeStatus::Skipped))
            .map(|node| match node.status {
                NodeStatus::Skipped => format!("- {}: omitido", node.id),
                _ => {
                    let outputs = node.outputs.as_ref().map(|outputs| {
                        let text = serde_json::to_string(outputs).unwrap_or_default();
                        if text.chars().count() > 400 { format!("{}…", text.chars().take(400).collect::<String>()) } else { text }
                    });
                    let branch = node.branch.as_deref().map(|branch| format!(" (eligió la rama {branch})")).unwrap_or_default();
                    format!("- {}: hecho{branch}; salidas {}", node.id, outputs.unwrap_or_else(|| "{}".to_string()))
                }
            })
            .collect::<Vec<_>>();
        if lines.is_empty() {
            "Todavía no corrió ningún nodo.".to_string()
        } else {
            lines.join("\n")
        }
    }
}

/// What the agent reads after a run.
pub fn run_result(view: &RunView, output: Option<&Map<String, Value>>) -> Value {
    let mut result = json!({
        "runId": view.id,
        "workflow": view.workflow,
        "status": view.status.id(),
        "nodes": view.nodes.iter().map(|node| {
            let mut entry = json!({ "id": node.id, "status": node.status });
            if let Some(object) = entry.as_object_mut() {
                if let Some(branch) = &node.branch { object.insert("branch".into(), json!(branch)); }
                if let Some(error) = &node.error { object.insert("error".into(), json!(error)); }
                if let Some(reason) = &node.stopped { object.insert("stopped".into(), json!(reason)); }
            }
            entry
        }).collect::<Vec<_>>(),
    });
    if let Some(object) = result.as_object_mut() {
        match view.status {
            RunStatus::Completed => {
                let whole = output.map(|output| Value::Object(output.clone())).unwrap_or(Value::Null);
                let text = serde_json::to_string(&whole).unwrap_or_default();
                object.insert("output".into(), if text.len() <= 20_000 { whole } else { view.output.clone().unwrap_or(Value::Null) });
                if !view.skipped_outputs.is_empty() {
                    object.insert("skippedOutputs".into(), json!(view.skipped_outputs));
                }
            }
            RunStatus::Stopped => {
                object.insert("stopReason".into(), json!(view.stop_reason));
            }
            _ => {
                object.insert("error".into(), json!(view.error));
            }
        }
    }
    result
}
