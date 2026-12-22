//! The agent's tools over the workflows: it lists and reads them, runs
//! one, and saves or deletes one (both with a confirmation that shows the
//! diagram and the changes). This module reads the arguments and writes
//! what the model and the confirmation read; the adapter does the work.

use std::collections::HashSet;
use std::time::Duration;

use serde_json::{json, Value};

use super::validate::Validation;
use super::views::WorkflowSummary;
use super::{NodeKind, Workflow, INPUT_NODE, OUTPUT_NODE};
use crate::error::BackendError;

pub const LIST_TOOL: &str = "list_workflows";
pub const GET_TOOL: &str = "get_workflow";
pub const RUN_TOOL: &str = "run_workflow";
pub const SAVE_TOOL: &str = "save_workflow";
pub const DELETE_TOOL: &str = "delete_workflow";
pub const WORKFLOW_TOOLS: [&str; 5] = [LIST_TOOL, GET_TOOL, RUN_TOOL, SAVE_TOOL, DELETE_TOOL];
/// Workflows the description of [`RUN_TOOL`] lists; `list_workflows` has
/// them all.
const MAX_DESCRIBED: usize = 30;
const MAX_RUN_TIMEOUT: Duration = Duration::from_secs(60 * 60);

pub fn is_workflow_tool(name: &str) -> bool {
    WORKFLOW_TOOLS.contains(&name)
}

/// Saving and deleting ask for confirmation.
pub fn is_workflow_write_tool(name: &str) -> bool {
    matches!(name, SAVE_TOOL | DELETE_TOOL)
}

pub fn name_argument(arguments: &Value) -> Result<String, BackendError> {
    super::validate_name(arguments.get("name").and_then(Value::as_str).unwrap_or_default())
}

/// What `run_workflow` asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRequest {
    pub name: String,
    pub inputs: Value,
    pub timeout: Option<Duration>,
}

impl RunRequest {
    pub fn from_arguments(arguments: &Value) -> Result<Self, BackendError> {
        let name = name_argument(arguments)?;
        let inputs = arguments.get("inputs").cloned().unwrap_or(Value::Null);
        let timeout = match arguments.get("timeoutSeconds").and_then(Value::as_f64) {
            Some(seconds) if seconds >= 1.0 => Some(Duration::from_secs_f64(seconds).min(MAX_RUN_TIMEOUT)),
            Some(_) => return Err(BackendError::invalid_input("timeoutSeconds es de al menos 1.")),
            None => None,
        };
        Ok(Self { name, inputs, timeout })
    }
}

/// The workflow `save_workflow` sends.
pub fn save_definition(arguments: &Value) -> Result<Workflow, BackendError> {
    let definition = arguments.get("definition").ok_or_else(|| BackendError::invalid_input("Falta definition: el JSON completo del workflow."))?;
    let workflow = super::from_value(definition)?;
    super::validate_name(&workflow.name)?;
    Ok(workflow)
}

fn node_label(workflow: &Workflow, id: &str) -> String {
    match workflow.node(id) {
        Some(node) => match node.kind {
            NodeKind::Script => format!("{id} (script {})", node.script.as_deref().unwrap_or("?")),
            NodeKind::Ai => format!("{id} (IA)"),
            NodeKind::Image => format!("{id} (Imagen)"),
        },
        None if id == INPUT_NODE => "Entrada".to_string(),
        None if id == OUTPUT_NODE => "Salida".to_string(),
        None => id.to_string(),
    }
}

fn edge_label(edge: &super::Edge) -> String {
    format!("{}.{} → {}.{}", edge.from.node, edge.from.port, edge.to.node, edge.to.port)
}

/// What changes from `old` to `new`: nodes added, removed or changed, and
/// wires added or removed.
pub fn changes(old: Option<&Workflow>, new: &Workflow) -> Vec<String> {
    let Some(old) = old else {
        let mut lines = new.nodes.iter().map(|node| format!("+ nodo {}", node_label(new, &node.id))).collect::<Vec<_>>();
        lines.extend(new.edges.iter().map(|edge| format!("+ cable {}", edge_label(edge))));
        return lines;
    };
    let mut lines = Vec::new();
    for node in &new.nodes {
        match old.node(&node.id) {
            None => lines.push(format!("+ nodo {}", node_label(new, &node.id))),
            Some(before) => {
                let moved_only = {
                    let mut same = before.clone();
                    same.position = node.position;
                    same == *node
                };
                if !moved_only {
                    lines.push(format!("~ nodo {}", node_label(new, &node.id)));
                }
            }
        }
    }
    for node in old.nodes.iter().filter(|node| new.node(&node.id).is_none()) {
        lines.push(format!("- nodo {}", node_label(old, &node.id)));
    }
    let before = old.edges.iter().collect::<HashSet<_>>();
    let after = new.edges.iter().collect::<HashSet<_>>();
    lines.extend(new.edges.iter().filter(|edge| !before.contains(edge)).map(|edge| format!("+ cable {}", edge_label(edge))));
    lines.extend(old.edges.iter().filter(|edge| !after.contains(edge)).map(|edge| format!("- cable {}", edge_label(edge))));
    if old.inputs != new.inputs {
        lines.push("~ entradas del workflow".to_string());
    }
    if old.outputs != new.outputs {
        lines.push("~ salidas del workflow".to_string());
    }
    if old.description != new.description {
        lines.push("~ descripción".to_string());
    }
    lines
}

fn mermaid_id(id: &str) -> String {
    match id {
        INPUT_NODE => "entrada".to_string(),
        OUTPUT_NODE => "salida".to_string(),
        other => format!("n_{other}"),
    }
}

fn mermaid_text(text: &str) -> String {
    text.replace(['"', '[', ']', '{', '}', '(', ')', '|'], " ")
}

/// The workflow as a Mermaid diagram, for the confirmation.
pub fn diagram(workflow: &Workflow) -> String {
    let mut lines = vec!["flowchart LR".to_string()];
    if !workflow.inputs.is_empty() {
        lines.push(format!("  entrada([\"Entrada: {}\"])", mermaid_text(&workflow.inputs.iter().map(|port| port.name.as_str()).collect::<Vec<_>>().join(", "))));
    }
    for node in &workflow.nodes {
        let label = mermaid_text(&node_label(workflow, &node.id));
        let shape = match node.kind {
            NodeKind::Ai => format!("{{{{\"{label}\"}}}}"),
            NodeKind::Image => format!("[/\"{label}\"/]"),
            NodeKind::Script => format!("[\"{label}\"]"),
        };
        lines.push(format!("  {}{shape}", mermaid_id(&node.id)));
    }
    if !workflow.outputs.is_empty() {
        lines.push(format!("  salida([\"Salida: {}\"])", mermaid_text(&workflow.outputs.iter().map(|port| port.name.as_str()).collect::<Vec<_>>().join(", "))));
    }
    for edge in &workflow.edges {
        let label = match edge.from.port.strip_prefix(super::BRANCH_PREFIX) {
            Some(branch) => format!("rama {branch}"),
            None => format!("{} → {}", edge.from.port, edge.to.port),
        };
        lines.push(format!("  {} -->|{}| {}", mermaid_id(&edge.from.node), mermaid_text(&label), mermaid_id(&edge.to.node)));
    }
    lines.join("\n")
}

/// The confirmation's title.
pub fn save_summary(workflow: &Workflow, exists: bool) -> String {
    if exists {
        format!("Cambiar el workflow {}", workflow.name)
    } else {
        format!("Crear el workflow {}", workflow.name)
    }
}

/// The confirmation's detail: where it goes, what changes and the diagram.
pub fn save_detail(old: Option<&Workflow>, new: &Workflow) -> String {
    let changes = changes(old, new);
    let changes = if changes.is_empty() { "Sin cambios en los nodos ni en los cables.".to_string() } else { changes.join("\n") };
    format!("{}\n\nCambios:\n{changes}\n\n```mermaid\n{}\n```", super::workflow_path(&new.name), diagram(new))
}

/// The description of [`RUN_TOOL`] with the workflows there are, each with
/// its inputs and outputs.
pub fn run_tool_description(base: &str, workflows: &[WorkflowSummary]) -> String {
    if workflows.is_empty() {
        return format!("{base}\n\nTodavía no hay workflows en .agent/workflows: armá uno con save_workflow cuando un trabajo se repita.");
    }
    let signature = |ports: &[super::PortSpec]| ports.iter().map(|port| format!("{}{}: {}", port.name, if port.required { "*" } else { "" }, port.kind.id())).collect::<Vec<_>>().join(", ");
    let mut lines = workflows
        .iter()
        .take(MAX_DESCRIBED)
        .map(|workflow| {
            let description = if workflow.description.is_empty() { "(sin descripción)" } else { workflow.description.as_str() };
            let mut notes = Vec::new();
            if workflow.read_only {
                notes.push("solo lectura");
            }
            if !workflow.valid {
                notes.push("con errores, no corre");
            }
            if workflow.uses_images {
                notes.push("genera imágenes");
            }
            let notes = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) };
            format!("- {}({}) -> {}{notes}: {description}", workflow.name, signature(&workflow.inputs), signature(&workflow.outputs))
        })
        .collect::<Vec<_>>();
    if workflows.len() > MAX_DESCRIBED {
        lines.push(format!("- … y {} más: list_workflows los muestra todos.", workflows.len() - MAX_DESCRIBED));
    }
    format!("{base}\n\nWorkflows disponibles (nombre(entradas; * = requerida) -> salidas: qué hace):\n{}", lines.join("\n"))
}

pub fn list_result(workflows: &[WorkflowSummary], unreadable: &[String], images: Option<&str>) -> Value {
    let mut result = json!({
        "workflows": workflows,
        "folder": super::WORKFLOWS_DIRECTORY,
        "imagesHere": images.is_none(),
        "note": "Corrélos con run_workflow, leé uno entero con get_workflow y armá o cambiá uno con save_workflow.",
    });
    if let Some(object) = result.as_object_mut() {
        if let Some(reason) = images {
            object.insert("imagesUnavailable".into(), json!(reason));
        }
        if !unreadable.is_empty() {
            object.insert("unreadable".into(), json!(unreadable));
        }
    }
    result
}

pub fn get_result(workflow: &Workflow, validation: &Validation) -> Value {
    json!({
        "workflow": workflow,
        "valid": validation.valid,
        "readOnly": validation.read_only,
        "errors": validation.errors,
        "warnings": validation.warnings,
        "order": validation.order,
    })
}

pub fn saved_result(workflow: &Workflow, replaced: bool, validation: &Validation) -> Value {
    json!({
        "saved": true,
        "replaced": replaced,
        "workflow": workflow.name,
        "file": super::workflow_path(&workflow.name),
        "readOnly": validation.read_only,
        "warnings": validation.warnings,
        "note": "Ya se puede correr con run_workflow y abrir en el panel Workflows.",
    })
}

/// The link a reply in the app carries to open a workflow in its editor.
pub fn open_link(name: &str) -> String {
    format!("[Abrir workflow](notia-workflow:{name})")
}

/// Adds the editor's link to what a save or a run returns, for a reply in
/// the app (Telegram cannot open it).
pub fn with_open_link(mut result: Value, name: &str) -> Value {
    if let Some(object) = result.as_object_mut() {
        object.insert("openLink".into(), json!(open_link(name)));
        object.insert("openLinkNote".into(), json!("Terminá tu respuesta con openLink tal cual: en la app abre el workflow en su editor."));
    }
    result
}

pub fn deleted_result(name: &str) -> Value {
    json!({ "deleted": true, "workflow": name, "file": super::workflow_path(name) })
}
