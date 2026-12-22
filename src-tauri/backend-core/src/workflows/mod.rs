//! Workflows: chains of the agent's support scripts (`.agent/scripts`)
//! wired as nodes, n8n style, plus two nodes of Notia's own: an AI node
//! (a turn of the AI engine with its own prompt, which turns what it gets
//! into the inputs of the next nodes and may choose a branch or stop the
//! run) and an Image node (the image model). A workflow is a JSON file in
//! `.agent/workflows/<name>.json` of the library, so it travels with the
//! sync and the person may copy it.
//!
//! This module holds every rule: the model and its normalization
//! ([`Workflow`]), the validation ([`validate`]), the order and the data
//! each node gets ([`plan`]), the run's state machine ([`run`]), the AI
//! node's request and answer ([`ai_node`]), the Image node's job
//! ([`image_node`]), the `{{name}}` placeholders ([`templates`]), the
//! agent's tools ([`tools`]) and what the panel shows ([`views`]). The
//! adapter reads and writes the files, runs each node and stores the runs.
//!
//! The graph is acyclic and its nodes run one at a time, in topological
//! order. The only branches are the ones an AI node chooses: a node whose
//! `$run` port gets a branch that was not chosen is skipped, and so is a
//! node whose required input comes from a skipped node.

pub mod ai_node;
pub mod edit;
pub mod image_node;
pub mod plan;
pub mod run;
pub mod templates;
pub mod tools;
pub mod validate;
pub mod views;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agent_scripts::ParameterKind;
use crate::error::BackendError;

pub const WORKFLOWS_DIRECTORY: &str = ".agent/workflows";
/// The folder's guide for the person, written when it is missing.
pub const README_PATH: &str = ".agent/workflows/README.md";
pub const README: &str = include_str!("../defaults/agent_workflows_readme.md");

pub const VERSION: u32 = 1;
pub const MAX_NODES: usize = 50;
pub const MAX_EDGES: usize = 200;
/// What one value that goes through a wire may weigh, as JSON.
pub const MAX_VALUE_BYTES: usize = 1024 * 1024;
/// What a workflow's file may weigh.
pub const MAX_FILE_BYTES: usize = 512 * 1024;
pub const MAX_WORKFLOWS: usize = 100;
const MAX_NAME_CHARS: usize = 64;
const MAX_DESCRIPTION_CHARS: usize = 500;
const MAX_PORT_DESCRIPTION_CHARS: usize = 300;
pub const MAX_PORTS: usize = 20;
pub const MAX_BRANCHES: usize = 8;
pub const MAX_PROMPT_CHARS: usize = 8_000;

/// The whole run, by default and with an Image node (each image may take
/// several minutes).
pub const DEFAULT_RUN_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const IMAGE_RUN_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// An AI node, by default and at most.
pub const DEFAULT_AI_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const MAX_AI_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Tool rounds of one AI node.
pub const MAX_AI_TOOL_ROUNDS: usize = 50;
/// Workflows a run may nest (a workflow run by the AI node of another).
pub const MAX_NESTING: usize = 4;

/// The fixed nodes: the workflow's inputs and its outputs.
pub const INPUT_NODE: &str = "$input";
pub const OUTPUT_NODE: &str = "$output";
/// The control input every node has: a branch wired to it decides
/// whether the node runs.
pub const RUN_PORT: &str = "$run";
/// The control output of an AI node's branch: `$branch:<name>`.
pub const BRANCH_PREFIX: &str = "$branch:";
/// The output every script and AI node has: its whole result.
pub const RESULT_PORT: &str = "result";

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Position {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
}

/// An input or an output: of the workflow, or of an AI node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortSpec {
    pub name: String,
    #[serde(rename = "type", default = "default_kind")]
    pub kind: ParameterKind,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

fn default_kind() -> ParameterKind {
    ParameterKind::String
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    #[default]
    Script,
    Ai,
    Image,
}

/// The tools an AI node may use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolMode {
    /// It only turns what it gets into its outputs and decides.
    #[default]
    None,
    /// It may search and read the library and run read-only scripts and
    /// workflows.
    Read,
    /// The Owner's tools; their confirmations are asked on the channel of
    /// whoever ran the workflow.
    Write,
}

impl ToolMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Sin herramientas",
            Self::Read => "Solo lectura",
            Self::Write => "Con herramientas que escriben",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiNodeConfig {
    #[serde(default)]
    pub prompt: String,
    /// A prompt file of `.agent/promps` that answers (`default.md` when
    /// there is none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default)]
    pub tools: ToolMode,
    #[serde(default)]
    pub inputs: Vec<PortSpec>,
    #[serde(default)]
    pub outputs: Vec<PortSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub branches: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageNodeConfig {
    #[serde(default)]
    pub prompt: String,
    /// `1:1`, `16:9`…; without it and without a size the image is square.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// A folder of the library where a copy of the image is saved too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_to: Option<String>,
    /// Text inputs of its own, for the prompt's placeholders.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<PortSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    #[serde(default)]
    pub kind: NodeKind,
    /// The script of a script node (its name, without `.py`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default)]
    pub position: Position,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<AiNodeConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ImageNodeConfig>,
    /// Fixed values of the inputs that get no wire.
    #[serde(default)]
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PortRef {
    pub node: String,
    pub port: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Edge {
    pub from: PortRef,
    pub to: PortRef,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    #[serde(default = "current_version")]
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub inputs: Vec<PortSpec>,
    #[serde(default)]
    pub outputs: Vec<PortSpec>,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_position: Option<Position>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_position: Option<Position>,
}

fn current_version() -> u32 {
    VERSION
}

fn one_line(text: &str, max: usize) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

/// A workflow name: lower case letters, digits and `_`, starting with a
/// letter (it is also the file name), like a script's.
pub fn validate_name(name: &str) -> Result<String, BackendError> {
    let name = name.trim().trim_end_matches(".json").to_string();
    if is_valid_name(&name) {
        Ok(name)
    } else {
        Err(BackendError::invalid_input(format!(
            "El nombre del workflow va en minúsculas, con letras, números y _, empezando con una letra y de hasta {MAX_NAME_CHARS} caracteres (por ejemplo gastos_del_mes)."
        )))
    }
}

pub(crate) fn is_valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && name.starts_with(|character: char| character.is_ascii_lowercase())
        && name.chars().all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_')
}

/// A node id, a port of a workflow or of an AI node, or a branch: letters,
/// digits and `_`, without `$`.
pub(crate) fn is_valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_NAME_CHARS && id.chars().all(|character| character.is_ascii_alphanumeric() || character == '_')
}

pub fn workflow_path(name: &str) -> String {
    format!("{WORKFLOWS_DIRECTORY}/{name}.json")
}

/// The workflow name of a file of the folder; `None` for other files.
pub fn name_of_file(file: &str) -> Option<String> {
    file.strip_suffix(".json").filter(|name| is_valid_name(name)).map(str::to_string)
}

/// Reads a workflow's file, normalized.
pub fn parse(text: &str) -> Result<Workflow, BackendError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(BackendError::invalid_input(format!("El workflow pesa más de {} KB.", MAX_FILE_BYTES / 1024)));
    }
    let mut workflow = serde_json::from_str::<Workflow>(text).map_err(|error| BackendError::invalid_input(format!("El workflow no es un JSON válido: {error}.")))?;
    normalize(&mut workflow);
    Ok(workflow)
}

/// Reads a workflow the agent or the editor sends (an object, or the
/// object as a JSON string), normalized.
pub fn from_value(value: &Value) -> Result<Workflow, BackendError> {
    let value = match value {
        Value::String(text) => serde_json::from_str::<Value>(text).map_err(|_| BackendError::invalid_input("definition tiene que ser el objeto JSON del workflow."))?,
        other => other.clone(),
    };
    let mut workflow = serde_json::from_value::<Workflow>(value).map_err(|error| BackendError::invalid_input(format!("El workflow no tiene la forma esperada: {error}.")))?;
    normalize(&mut workflow);
    Ok(workflow)
}

/// The file Notia writes: indented JSON, ending in a new line.
pub fn to_file(workflow: &Workflow) -> String {
    let mut text = serde_json::to_string_pretty(workflow).unwrap_or_else(|_| "{}".to_string());
    text.push('\n');
    text
}

/// Trims texts, drops repeated edges and, when an input gets both a wire
/// and a fixed value, keeps the wire (the fixed value goes).
pub fn normalize(workflow: &mut Workflow) {
    workflow.name = workflow.name.trim().trim_end_matches(".json").to_string();
    workflow.description = one_line(&workflow.description, MAX_DESCRIPTION_CHARS);
    for port in workflow.inputs.iter_mut().chain(workflow.outputs.iter_mut()) {
        normalize_port(port);
    }
    // An output of the workflow is not required: it always gets a wire.
    workflow.outputs.iter_mut().for_each(|port| port.required = false);
    for node in &mut workflow.nodes {
        node.id = node.id.trim().to_string();
        node.script = node.script.take().map(|script| script.trim().trim_end_matches(".py").to_string()).filter(|script| !script.is_empty());
        if let Some(ai) = node.ai.as_mut() {
            ai.prompt = ai.prompt.trim().to_string();
            ai.agent = ai.agent.take().map(|agent| agent.trim().to_string()).filter(|agent| !agent.is_empty());
            ai.inputs.iter_mut().chain(ai.outputs.iter_mut()).for_each(normalize_port);
            ai.outputs.iter_mut().for_each(|port| port.required = false);
            ai.branches = ai.branches.iter().map(|branch| branch.trim().to_string()).filter(|branch| !branch.is_empty()).collect();
        }
        if let Some(image) = node.image.as_mut() {
            image.prompt = image.prompt.trim().to_string();
            image.aspect = image.aspect.take().map(|aspect| aspect.trim().replace(' ', "")).filter(|aspect| !aspect.is_empty());
            image.save_to = image.save_to.take().map(|folder| folder.trim().trim_matches('/').to_string()).filter(|folder| !folder.is_empty());
            image.inputs.iter_mut().for_each(normalize_port);
        }
        node.values.retain(|_, value| !value.is_null());
    }
    let mut seen = std::collections::HashSet::new();
    workflow.edges.retain(|edge| seen.insert(edge.clone()));
    for edge in &workflow.edges {
        if let Some(node) = workflow.nodes.iter_mut().find(|node| node.id == edge.to.node) {
            node.values.remove(&edge.to.port);
        }
    }
}

fn normalize_port(port: &mut PortSpec) {
    port.name = port.name.trim().to_string();
    port.description = one_line(&port.description, MAX_PORT_DESCRIPTION_CHARS);
}

impl Workflow {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Whether it has an Image node, which only runs where the image model is.
    pub fn uses_images(&self) -> bool {
        self.nodes.iter().any(|node| node.kind == NodeKind::Image)
    }

    /// The time of the whole run.
    pub fn run_timeout(&self) -> Duration {
        if self.uses_images() {
            IMAGE_RUN_TIMEOUT
        } else {
            DEFAULT_RUN_TIMEOUT
        }
    }

    /// A new, empty workflow with its fixed nodes.
    pub fn empty(name: &str) -> Self {
        Self {
            version: VERSION,
            name: name.to_string(),
            description: String::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            nodes: Vec::new(),
            edges: Vec::new(),
            input_position: Some(Position { x: 0.0, y: 120.0 }),
            output_position: Some(Position { x: 720.0, y: 120.0 }),
        }
    }
}

impl Node {
    /// The time a node may take: what it says, within the limits of its kind.
    pub fn timeout(&self) -> Duration {
        let (default, max) = match self.kind {
            NodeKind::Script => (crate::agent_scripts::DEFAULT_TIMEOUT, Duration::from_secs(30 * 60)),
            NodeKind::Ai => (DEFAULT_AI_TIMEOUT, MAX_AI_TIMEOUT),
            // The image engine cuts at 20 minutes on its own.
            NodeKind::Image => (Duration::from_secs(20 * 60), Duration::from_secs(20 * 60)),
        };
        self.timeout_seconds.filter(|seconds| *seconds >= 1).map_or(default, |seconds| Duration::from_secs(seconds).min(max))
    }
}

/// The turn of an AI node: which workflow and node it is, the tools of its
/// mode and the workflows running above it (`chain`, the outermost first,
/// this one last), so a run from its tools never runs one of them again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowNodeTurn {
    pub run_id: String,
    pub workflow: String,
    pub node: String,
    pub tools: ToolMode,
    #[serde(default)]
    pub chain: Vec<String>,
}

/// A run from the AI node of a workflow may not run that workflow again,
/// nor nest more than [`MAX_NESTING`] workflows.
pub fn check_nesting(chain: &[String], name: &str) -> Result<(), BackendError> {
    if chain.iter().any(|running| running == name) {
        return Err(BackendError::invalid_input(format!("El workflow {name} ya está corriendo más arriba: un workflow no puede correrse a sí mismo desde su nodo IA.")));
    }
    if chain.len() >= MAX_NESTING {
        return Err(BackendError::invalid_input(format!("Hay {MAX_NESTING} workflows anidados: no se puede correr otro desde un nodo IA.")));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
