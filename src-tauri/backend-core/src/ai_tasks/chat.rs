//! The side chat of the «Tareas IA» panel: an ephemeral conversation about
//! the task on screen and the part of its workflow the person tapped (the
//! plan, a step, a review, the end). The interface sends only the task id
//! and the node id of the workflow (`workflow_mermaid`); this module checks
//! that node and writes what the agent reads about it, and how it changes
//! the task from the chat.

use serde::Deserialize;

use super::{clipped, AiTask, AiTaskPhase, AiTaskStatus};
use crate::error::BackendError;

/// Characters of a step's report and of the result the chat reads; the
/// rest it reads with `get_ai_task`.
const REPORT_CHARS: usize = 3_000;
const NOTES_CHARS: usize = 1_500;

/// What the side chat talks about.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTaskChatFocus {
    pub task_id: String,
    /// A node of the workflow: `start`, `plan`, `s1`…, `r1`…, `fin`; none
    /// for the whole task.
    #[serde(default)]
    pub node: Option<String>,
}

/// The part of the workflow a node id names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusNode {
    Task,
    Request,
    Plan,
    Step(usize),
    Review(usize),
    End,
}

/// Reads a node id of the task's workflow; any other id is refused.
pub fn focus_node(task: &AiTask, node: Option<&str>) -> Result<FocusNode, BackendError> {
    let Some(node) = node.map(str::trim).filter(|node| !node.is_empty()) else {
        return Ok(FocusNode::Task);
    };
    let unknown = || BackendError::invalid_input("Esa parte del flujo no es de esta tarea.");
    match node {
        "start" => Ok(FocusNode::Request),
        "plan" => Ok(FocusNode::Plan),
        "fin" => Ok(FocusNode::End),
        _ if node.starts_with('s') => task.steps.iter().position(|step| step.id == node).map(FocusNode::Step).ok_or_else(unknown),
        _ => {
            let number = node.strip_prefix('r').and_then(|rest| rest.parse::<usize>().ok()).filter(|number| *number > 0).ok_or_else(unknown)?;
            // A review node exists once the round has steps (it may be running).
            if number as u32 <= task.current_round() + 1 && !task.steps.is_empty() {
                Ok(FocusNode::Review(number))
            } else {
                Err(unknown())
            }
        }
    }
}

/// «Paso 2 · Leer el índice», for the chat's header.
pub fn focus_label(task: &AiTask, node: FocusNode) -> String {
    match node {
        FocusNode::Task => "Toda la tarea".to_string(),
        FocusNode::Request => "Pedido".to_string(),
        FocusNode::Plan => "Plan".to_string(),
        FocusNode::Step(index) => format!("Paso {} · {}", index + 1, clipped(&task.steps[index].title, 60)),
        FocusNode::Review(number) => format!("Review {number}"),
        FocusNode::End => "Resultado".to_string(),
    }
}

fn lines_of(heading: &str, items: &[String]) -> String {
    if items.is_empty() {
        return String::new();
    }
    format!("\n{heading}:\n{}", items.iter().map(|item| format!("- {}", item.trim())).collect::<Vec<_>>().join("\n"))
}

fn focus_section(task: &AiTask, node: FocusNode) -> String {
    match node {
        FocusNode::Task => "La persona mira la tarea entera.".to_string(),
        FocusNode::Request => "La persona tocó el pedido (el objetivo de la tarea).".to_string(),
        FocusNode::Plan => {
            "La persona tocó el Plan: el paso del Planificador, que arma los pasos. Para cambiar el plan, cambiá el objetivo (resume_ai_task con goal) o el pedido de un paso.".to_string()
        }
        FocusNode::Step(index) => {
            let step = &task.steps[index];
            let mut text = format!(
                "La persona tocó el paso {} «{}» ({}{}).\nPedido del paso:\n{}",
                index + 1,
                step.title,
                step.status.label().to_lowercase(),
                if step.pause_before { ", la tarea se pausa antes de hacerlo" } else { "" },
                if step.detail.trim().is_empty() { "(sin detalle)" } else { step.detail.trim() },
            );
            if let Some(report) = step.report.as_deref() {
                text.push_str(&format!("\nInforme:\n{}", clipped(report, REPORT_CHARS)));
            }
            if !step.notes.is_empty() {
                text.push_str(&format!("\nAvance:\n{}", clipped(&step.notes.join("\n\n"), NOTES_CHARS)));
            }
            text.push_str(&lines_of("Indicaciones de la persona para este paso", &step.guidance));
            text
        }
        FocusNode::Review(number) => match task.reviews.get(number - 1) {
            Some(review) => format!(
                "La persona tocó la revisión {number} ({}):\n{}",
                if review.approved { "aprobada" } else { "pidió rehacer" },
                clipped(&review.feedback, REPORT_CHARS)
            ),
            None => format!("La persona tocó la revisión {number}, que todavía no terminó."),
        },
        FocusNode::End => match task.result.as_deref() {
            Some(result) => format!("La persona tocó el resultado:\n{}", clipped(result, REPORT_CHARS)),
            None => format!("La persona tocó el final de la tarea ({}).", task.status.label().to_lowercase()),
        },
    }
}

/// What the agent of the side chat reads before the person's message: the
/// task, the part tapped, what runs now and how it changes the task.
/// `running` is the phase that works now, and its step.
pub fn chat_context(task: &AiTask, node: FocusNode, running: Option<(AiTaskPhase, Option<usize>)>) -> String {
    let plan = task
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let pause = if step.pause_before { " · pausa antes" } else { "" };
            format!("{}. {} ({}{pause})", index + 1, step.title, step.status.label().to_lowercase())
        })
        .collect::<Vec<_>>();
    let now = match running {
        Some((AiTaskPhase::Executor, Some(index))) => format!("Ahora trabaja el Ejecutor en el paso {}.", index + 1),
        Some((phase, _)) => format!("Ahora trabaja el {}.", phase.label()),
        None if task.status == AiTaskStatus::Paused => "Está pausada: nada corre hasta que la reanuden.".to_string(),
        None => "Ningún agente corre ahora.".to_string(),
    };
    let mut text = format!(
        "Tarea IA en pantalla: «{}» (task: {}) · {}.\n{now}\nObjetivo:\n{}",
        task.title,
        task.id,
        task.status.label(),
        task.goal.trim()
    );
    if plan.is_empty() {
        text.push_str("\nTodavía no tiene plan.");
    } else {
        text.push_str(&format!("\nPlan:\n{}", plan.join("\n")));
    }
    text.push_str(&lines_of("Indicaciones de la persona para toda la tarea", &task.guidance));
    if let Some(error) = task.error.as_deref() {
        text.push_str(&format!("\nError: {error}"));
    }
    text.push_str(&format!("\n\n{}", focus_section(task, node)));
    text.push_str(
        "\n\nQué podés hacer desde este chat (con el id de task de arriba; «este paso» o «acá» es lo que tocó la persona):\n\
- guide_ai_task: darle una indicación o feedback al agente que trabaja; con step para un paso. Si ese paso corre ahora, la lee en su próxima ronda, sin empezar de nuevo; si no, la lee cuando le toque.\n\
- edit_ai_task_step: cambiar el pedido (title, detail) de un paso. Si está en curso, el Ejecutor lo empieza de nuevo con el pedido nuevo; si ya estaba hecho, se vuelve a hacer.\n\
- resume_ai_task con goal: cambiar la tarea entera (el objetivo completo nuevo); conserva los pasos hechos y planifica lo que falta.\n\
- pause_ai_task: pausarla ahora, o con step para que se pause al llegar a ese paso (clear para sacar esa pausa). resume_ai_task la sigue desde donde quedó.\n\
- get_ai_task con step: leer un informe completo.\n\
Si la persona solo pregunta, respondé sin cambiar la tarea. Para cambiarla, usá estas herramientas: nunca crees otra tarea para esto.",
    );
    text
}
