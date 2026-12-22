//! The AI node: a turn of the AI engine inside a workflow. Its request is
//! the node's own prompt with the placeholders replaced, the inputs the
//! prompt does not name (in a JSON block, so the model sees everything the
//! node got), what the run did so far and, at the end, the answer's format
//! Notia reads: a JSON object with the node's outputs, the branch it
//! chooses (`$branch`) or why it stops the workflow (`$stop`). The person's
//! prompt goes first, so it cannot break that reading.

use serde_json::{Map, Value};

use super::templates;
use super::{AiNodeConfig, ToolMode};
use crate::agent_scripts::ParameterKind;

pub const BRANCH_KEY: &str = "$branch";
pub const STOP_KEY: &str = "$stop";

/// What an AI node answered.
#[derive(Debug, Clone, PartialEq)]
pub struct AiAnswer {
    pub outputs: Map<String, Value>,
    pub branch: Option<String>,
    pub stop: Option<String>,
}

/// The inputs as the prompt sees them: an image is replaced by a mention of
/// the image attached to the request.
fn prompt_values(config: &AiNodeConfig, inputs: &Map<String, Value>) -> Map<String, Value> {
    let mut number = 0;
    inputs
        .iter()
        .map(|(name, value)| {
            let image = config.inputs.iter().any(|port| port.name == *name && port.kind == ParameterKind::Image);
            if image {
                number += 1;
                (name.clone(), Value::String(format!("[imagen adjunta {number}]")))
            } else {
                (name.clone(), value.clone())
            }
        })
        .collect()
}

/// The names of the image inputs that arrived, in the order of the
/// attachments.
pub fn image_inputs<'a>(config: &'a AiNodeConfig, inputs: &Map<String, Value>) -> Vec<&'a str> {
    inputs
        .keys()
        .filter_map(|name| config.inputs.iter().find(|port| port.name == *name && port.kind == ParameterKind::Image))
        .map(|port| port.name.as_str())
        .collect()
}

fn format_section(config: &AiNodeConfig) -> String {
    let mut lines = vec![
        "## Formato de la respuesta".to_string(),
        "Cuando termines, respondé SOLO con un objeto JSON, sin texto antes ni después y sin bloque de código. Notia lo lee para pasarle tus salidas a los nodos siguientes.".to_string(),
    ];
    if config.outputs.is_empty() {
        lines.push("Este nodo no declara salidas: el objeto puede tener las claves que quieras (llega entero por result).".to_string());
    } else {
        lines.push("Claves obligatorias (cada una con su tipo):".to_string());
        for output in &config.outputs {
            let description = if output.description.is_empty() { String::new() } else { format!(": {}", output.description) };
            lines.push(format!("- \"{}\" ({}){description}", output.name, output.kind.id()));
        }
    }
    if !config.branches.is_empty() {
        let names = config.branches.iter().map(|branch| format!("\"{branch}\"")).collect::<Vec<_>>().join(", ");
        lines.push(format!("- \"{BRANCH_KEY}\": la rama por la que sigue el workflow, una de {names}."));
    }
    lines.push(format!(
        "Si el workflow no debe seguir (falta algo esencial, no tiene sentido continuar), respondé {{\"{STOP_KEY}\": \"el motivo\"}}: el workflow termina como detenido y quien lo corrió lee el motivo. No lo uses para un detalle que podés resolver."
    ));
    lines.join("\n")
}

/// The request of an AI node's turn.
pub fn request(config: &AiNodeConfig, workflow: &str, node_id: &str, inputs: &Map<String, Value>, run_state: &str) -> String {
    let values = prompt_values(config, inputs);
    let prompt = templates::render(&config.prompt, &values);
    let named = templates::placeholders(&config.prompt);
    let rest = values.iter().filter(|(name, _)| !named.contains(name)).map(|(name, value)| (name.clone(), value.clone())).collect::<Map<_, _>>();
    let tools = match config.tools {
        ToolMode::None => "No tenés herramientas en este nodo: trabajá solo con lo que recibiste.",
        ToolMode::Read => "Podés usar herramientas que solo leen (buscar y leer la biblioteca, scripts y workflows de solo lectura) antes de responder.",
        ToolMode::Write => "Podés usar las herramientas del Owner antes de responder; las que cambian algo piden confirmación como siempre.",
    };
    let mut sections = vec![
        format!("Sos el nodo IA «{node_id}» del workflow «{workflow}». No ves ninguna conversación: solo este pedido y lo que te llegó por los cables. {tools}"),
        format!("## Pedido\n{prompt}"),
    ];
    if !rest.is_empty() {
        sections.push(format!("## Otras entradas del nodo\n```json\n{}\n```", serde_json::to_string_pretty(&Value::Object(rest)).unwrap_or_default()));
    }
    sections.push(format!("## Lo que ya corrió del workflow\n{run_state}"));
    sections.push(format_section(config));
    sections.join("\n\n")
}

/// The JSON object of an answer: the whole text, a fenced block or the
/// first `{` to the last `}`.
fn answer_object(text: &str) -> Option<Map<String, Value>> {
    let text = text.trim();
    if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) {
        return Some(object);
    }
    if let Some(start) = text.find("```") {
        let after = &text[start + 3..];
        let body = after.split_once('\n').map_or(after, |(_, body)| body);
        if let Some(end) = body.find("```") {
            if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(body[..end].trim()) {
                return Some(object);
            }
        }
    }
    let (start, end) = (text.find('{')?, text.rfind('}')?);
    match serde_json::from_str::<Value>(&text[start..=end]) {
        Ok(Value::Object(object)) => Some(object),
        _ => None,
    }
}

/// Reads an AI node's answer. `Err` says what is wrong, for the request
/// that asks the model to fix it.
pub fn parse_answer(config: &AiNodeConfig, text: &str) -> Result<AiAnswer, String> {
    let mut object = answer_object(text).ok_or_else(|| "la respuesta no es un objeto JSON".to_string())?;
    if let Some(stop) = object.remove(STOP_KEY) {
        let reason = stop.as_str().map(str::trim).filter(|reason| !reason.is_empty()).ok_or_else(|| format!("{STOP_KEY} tiene que ser un texto con el motivo"))?;
        object.remove(BRANCH_KEY);
        return Ok(AiAnswer { outputs: object, branch: None, stop: Some(reason.to_string()) });
    }
    let branch = match object.remove(BRANCH_KEY) {
        None if config.branches.is_empty() => None,
        None => return Err(format!("falta {BRANCH_KEY}: una de {}", config.branches.join(", "))),
        Some(Value::String(branch)) if config.branches.iter().any(|own| *own == branch.trim()) => Some(branch.trim().to_string()),
        Some(_) if config.branches.is_empty() => None,
        Some(other) => return Err(format!("{BRANCH_KEY} tiene que ser una de {}, y fue {other}", config.branches.join(", "))),
    };
    let mut problems = Vec::new();
    for output in &config.outputs {
        match object.get(&output.name) {
            None | Some(Value::Null) => problems.push(format!("falta la clave {}", output.name)),
            Some(value) => match super::run::coerce(value.clone(), super::validate::PortKind::Typed(output.kind)) {
                Ok(value) => {
                    object.insert(output.name.clone(), value);
                }
                Err(error) => problems.push(format!("la clave {} {error}", output.name)),
            },
        }
    }
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    Ok(AiAnswer { outputs: object, branch, stop: None })
}

/// The request that asks the model, once, to fix its answer.
pub fn correction(error: &str) -> String {
    format!("Tu respuesta no se pudo usar: {error}. Respondé de nuevo SOLO con el objeto JSON del formato pedido, sin texto antes ni después.")
}

/// The outputs of an AI node: what it declared, plus `result` with the
/// whole object.
pub fn node_outputs(answer: &AiAnswer) -> Map<String, Value> {
    let mut outputs = answer.outputs.clone();
    outputs.insert(super::RESULT_PORT.to_string(), Value::Object(answer.outputs.clone()));
    outputs
}
