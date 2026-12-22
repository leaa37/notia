//! What the editor asks for: each gesture on the canvas (add a node, wire
//! two ports, type a value…) is an operation Rust applies to the workflow
//! and normalizes; the editor draws what comes back. Node ids and the type
//! a typed value takes are decided here, never in the interface.

use serde::Deserialize;
use serde_json::{Map, Value};

use super::validate::{compatible, node_ports, Catalog, PortKind};
use super::{AiNodeConfig, Edge, ImageNodeConfig, Node, NodeKind, PortRef, PortSpec, Position, ToolMode, Workflow, INPUT_NODE, OUTPUT_NODE, RUN_PORT};
use crate::agent_scripts::ParameterKind;
use crate::error::BackendError;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum EditOperation {
    AddNode { kind: NodeKind, #[serde(default)] script: Option<String>, position: Position },
    RemoveNode { node: String },
    MoveNode { node: String, position: Position },
    Connect { from: PortRef, to: PortRef },
    Disconnect { from: PortRef, to: PortRef },
    /// A fixed value as the person typed it; empty clears it.
    SetValue { node: String, port: String, text: String },
    SetTimeout { node: String, #[serde(default)] seconds: Option<u64> },
    SetAi { node: String, config: AiNodeConfig },
    SetImage { node: String, config: ImageNodeConfig },
    /// The inputs (`$input`) or outputs (`$output`) of the workflow.
    SetPorts { node: String, ports: Vec<PortSpec> },
    SetDescription { description: String },
}

fn invalid(message: impl Into<String>) -> BackendError {
    BackendError::invalid_input(message)
}

/// A new node id from `base`: `leer_csv`, `leer_csv_2`…
fn new_id(workflow: &Workflow, base: &str) -> String {
    let base = base.chars().filter(|character| character.is_ascii_alphanumeric() || *character == '_').collect::<String>().to_lowercase();
    let base = if base.is_empty() { "nodo".to_string() } else { base };
    let taken = |id: &str| workflow.nodes.iter().any(|node| node.id == id);
    if !taken(&base) {
        return base;
    }
    (2..).map(|number| format!("{base}_{number}")).find(|id| !taken(id)).expect("a free id")
}

fn default_ai() -> AiNodeConfig {
    AiNodeConfig {
        prompt: String::new(),
        agent: None,
        tools: ToolMode::None,
        inputs: vec![PortSpec { name: "entrada".into(), kind: ParameterKind::String, required: true, description: String::new() }],
        outputs: vec![PortSpec { name: "salida".into(), kind: ParameterKind::String, required: false, description: String::new() }],
        branches: Vec::new(),
    }
}

/// A typed value as its port's type: a number, `true`/`false`, JSON for a
/// list or an object; `None` when the text is empty.
pub fn typed_value(text: &str, kind: PortKind) -> Result<Option<Value>, BackendError> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let trimmed = text.trim();
    let value = match kind {
        PortKind::Typed(ParameterKind::String) | PortKind::Any => Value::String(text.to_string()),
        PortKind::Typed(ParameterKind::Number) => {
            let number = trimmed.replace(',', ".").parse::<f64>().map_err(|_| invalid("Escribí un número."))?;
            serde_json::Number::from_f64(number).map(Value::Number).ok_or_else(|| invalid("Escribí un número."))?
        }
        PortKind::Typed(ParameterKind::Integer) => Value::from(trimmed.parse::<i64>().map_err(|_| invalid("Escribí un número entero."))?),
        PortKind::Typed(ParameterKind::Boolean) => match trimmed.to_lowercase().as_str() {
            "true" | "sí" | "si" | "verdadero" => Value::Bool(true),
            "false" | "no" | "falso" => Value::Bool(false),
            _ => return Err(invalid("Elegí sí o no.")),
        },
        PortKind::Typed(ParameterKind::Array) => match serde_json::from_str::<Value>(trimmed) {
            Ok(value @ Value::Array(_)) => value,
            _ => return Err(invalid("Escribí una lista en JSON, por ejemplo [\"a\", \"b\"].")),
        },
        PortKind::Typed(ParameterKind::Object) => match serde_json::from_str::<Value>(trimmed) {
            Ok(value @ Value::Object(_)) => value,
            _ => return Err(invalid("Escribí un objeto en JSON, por ejemplo {\"clave\": \"valor\"}.")),
        },
        PortKind::Typed(ParameterKind::Image) => return Err(invalid("Una imagen solo llega por cable.")),
        PortKind::Control => return Err(invalid("$run no lleva valor.")),
    };
    Ok(Some(value))
}

/// The inputs a form sends (each typed as text) as the types the workflow
/// declares; an empty field is left out. `Err` with each wrong field and
/// why.
pub fn form_values(spec: &[PortSpec], given: &Map<String, Value>) -> Result<Map<String, Value>, Vec<(String, String)>> {
    let mut values = Map::new();
    let mut errors = Vec::new();
    for (name, value) in given {
        let kind = spec.iter().find(|port| port.name == *name).map(|port| PortKind::Typed(port.kind)).unwrap_or(PortKind::Any);
        match value {
            Value::String(text) => match typed_value(text, kind) {
                Ok(Some(value)) => {
                    values.insert(name.clone(), value);
                }
                Ok(None) => {}
                Err(error) => errors.push((name.clone(), error.message)),
            },
            Value::Null => {}
            other => {
                values.insert(name.clone(), other.clone());
            }
        }
    }
    if errors.is_empty() {
        Ok(values)
    } else {
        Err(errors)
    }
}

/// The edges whose ports no longer exist go (after a node's ports change).
fn prune_edges(workflow: &mut Workflow, catalog: &Catalog) {
    let ports = |node: &str| node_ports(workflow, node, catalog);
    let kept = workflow
        .edges
        .iter()
        .filter(|edge| ports(&edge.from.node).output(&edge.from.port).is_some() && ports(&edge.to.node).input(&edge.to.port).is_some())
        .cloned()
        .collect::<Vec<_>>();
    workflow.edges = kept;
}

fn node_mut<'a>(workflow: &'a mut Workflow, id: &str) -> Result<&'a mut Node, BackendError> {
    workflow.nodes.iter_mut().find(|node| node.id == id).ok_or_else(|| invalid("Ese nodo ya no está en el workflow."))
}

/// Applies an editor operation; the workflow comes back normalized.
pub fn apply(mut workflow: Workflow, operation: EditOperation, catalog: &Catalog) -> Result<Workflow, BackendError> {
    match operation {
        EditOperation::AddNode { kind, script, position } => {
            if workflow.nodes.len() >= super::MAX_NODES {
                return Err(invalid(format!("Un workflow tiene hasta {} nodos.", super::MAX_NODES)));
            }
            let (id, script, ai, image) = match kind {
                NodeKind::Script => {
                    let name = script.ok_or_else(|| invalid("Elegí el script del nodo."))?;
                    if !catalog.scripts.iter().any(|known| known.name == name) {
                        return Err(invalid(format!("No hay un script {name} en .agent/scripts.")));
                    }
                    (new_id(&workflow, &name), Some(name), None, None)
                }
                NodeKind::Ai => (new_id(&workflow, "ia"), None, Some(default_ai()), None),
                NodeKind::Image => (new_id(&workflow, "imagen"), None, None, Some(ImageNodeConfig { aspect: Some("1:1".into()), ..Default::default() })),
            };
            workflow.nodes.push(Node { id, kind, script, position, timeout_seconds: None, ai, image, values: Map::new() });
        }
        EditOperation::RemoveNode { node } => {
            if !workflow.nodes.iter().any(|known| known.id == node) {
                return Err(invalid("Ese nodo ya no está en el workflow."));
            }
            workflow.nodes.retain(|known| known.id != node);
            workflow.edges.retain(|edge| edge.from.node != node && edge.to.node != node);
        }
        EditOperation::MoveNode { node, position } => match node.as_str() {
            INPUT_NODE => workflow.input_position = Some(position),
            OUTPUT_NODE => workflow.output_position = Some(position),
            _ => node_mut(&mut workflow, &node)?.position = position,
        },
        EditOperation::Connect { from, to } => {
            if from.node == to.node {
                return Err(invalid("Un nodo no puede conectarse consigo mismo."));
            }
            let source = node_ports(&workflow, &from.node, catalog);
            let target = node_ports(&workflow, &to.node, catalog);
            let output = source.output(&from.port).ok_or_else(|| invalid("Esa salida no existe."))?;
            let input = target.input(&to.port).ok_or_else(|| invalid("Esa entrada no existe."))?;
            if !compatible(output.port_kind, input.port_kind) {
                return Err(invalid(format!("Una salida {} no entra en una entrada {}.", output.kind, input.kind)));
            }
            // An input gets one wire: a new one replaces the old (but `$run`,
            // which joins branches).
            if to.port != RUN_PORT {
                workflow.edges.retain(|edge| edge.to != to);
            }
            let edge = Edge { from, to };
            if !workflow.edges.contains(&edge) {
                workflow.edges.push(edge);
            }
            if super::plan::execution_order(&workflow).is_err() {
                return Err(invalid("Ese cable cerraría un ciclo: el workflow no puede volver hacia atrás."));
            }
        }
        EditOperation::Disconnect { from, to } => {
            let edge = Edge { from, to };
            workflow.edges.retain(|known| *known != edge);
        }
        EditOperation::SetValue { node, port, text } => {
            let input = node_ports(&workflow, &node, catalog).input(&port).cloned().ok_or_else(|| invalid("Esa entrada no existe."))?;
            let value = typed_value(&text, input.port_kind)?;
            let target = node_mut(&mut workflow, &node)?;
            match value {
                Some(value) => {
                    target.values.insert(port.clone(), value);
                    workflow.edges.retain(|edge| !(edge.to.node == node && edge.to.port == port));
                }
                None => {
                    target.values.remove(&port);
                }
            }
        }
        EditOperation::SetTimeout { node, seconds } => node_mut(&mut workflow, &node)?.timeout_seconds = seconds.filter(|seconds| *seconds >= 1),
        EditOperation::SetAi { node, config } => {
            let target = node_mut(&mut workflow, &node)?;
            if target.kind != NodeKind::Ai {
                return Err(invalid("Ese nodo no es un nodo IA."));
            }
            target.ai = Some(config);
            prune_edges(&mut workflow, catalog);
        }
        EditOperation::SetImage { node, config } => {
            let target = node_mut(&mut workflow, &node)?;
            if target.kind != NodeKind::Image {
                return Err(invalid("Ese nodo no es un nodo Imagen."));
            }
            target.image = Some(config);
            prune_edges(&mut workflow, catalog);
        }
        EditOperation::SetPorts { node, ports } => {
            match node.as_str() {
                INPUT_NODE => workflow.inputs = ports,
                OUTPUT_NODE => workflow.outputs = ports,
                _ => return Err(invalid("Solo la Entrada y la Salida del workflow tienen puertos propios.")),
            }
            prune_edges(&mut workflow, catalog);
        }
        EditOperation::SetDescription { description } => workflow.description = description,
    }
    super::normalize(&mut workflow);
    Ok(workflow)
}
