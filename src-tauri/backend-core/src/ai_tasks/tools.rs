//! The agent's tools over its tasks: it creates them (only it does), lists
//! and reads them, cancels, pauses, resumes, reviews again and deletes them,
//! changes what a step asks for and passes the person's indications to the
//! agent that works. This
//! module reads the arguments, finds the task a call names and writes the
//! views the model reads and the confirmation texts; the adapter stores and
//! runs the tasks.

use serde_json::{json, Value};

use super::{clipped, AiTask, AiTaskStatus, StepStatus, MAX_GOAL_CHARS, MAX_GUIDANCE_CHARS, MAX_STEP_DETAIL_CHARS, MAX_TITLE_CHARS};
use crate::ai_actions::fold;
use crate::error::{BackendError, BackendErrorCode};

pub const AI_TASK_READ_TOOLS: [&str; 2] = ["list_ai_tasks", "get_ai_task"];
pub const AI_TASK_WRITE_TOOLS: [&str; 8] = [
    "create_ai_task",
    "cancel_ai_task",
    "resume_ai_task",
    "review_ai_task",
    "delete_ai_task",
    "pause_ai_task",
    "edit_ai_task_step",
    "guide_ai_task",
];
/// Report characters per step `get_ai_task` shows.
const TOOL_REPORT_CHARS: usize = 3_000;

pub fn is_ai_task_tool(name: &str) -> bool {
    AI_TASK_READ_TOOLS.contains(&name) || is_ai_task_write_tool(name) || name == super::waits::WAIT_TOOL
}

pub fn is_ai_task_write_tool(name: &str) -> bool {
    AI_TASK_WRITE_TOOLS.contains(&name)
}

fn text(arguments: &Value, name: &str) -> Option<String> {
    arguments.get(name).and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty()).map(str::to_string)
}

/// The tools of a phase's run: no task tool that creates or changes tasks
/// and none of the agent's own plan tools (the task has its plan); the
/// planner and the review only read; only the executor waits.
/// The planner and the review keep `run_agent_script` and `run_workflow`
/// too, but run only the scripts whose header says `readonly: true` and the
/// workflows that only read (the runtime checks it).
pub fn phase_tools(tools: Vec<crate::ToolDefinition>, phase: super::AiTaskPhase, library_search: bool) -> Vec<crate::ToolDefinition> {
    let tools = if phase.writes() { tools } else { read_only_tools(tools, library_search) };
    tools
        .into_iter()
        .filter(|tool| {
            !is_ai_task_write_tool(&tool.name)
                && (phase == super::AiTaskPhase::Executor || tool.name != super::waits::WAIT_TOOL)
                && !matches!(tool.name.as_str(), "set_agent_execution_plan" | "set_task_execution_plan" | "create_agent_plan" | "update_agent_plan")
        })
        .collect()
}

/// The tools of a run that may not change anything, with the ones that run
/// read-only scripts and workflows (the runtime refuses the others).
pub fn read_only_tools(tools: Vec<crate::ToolDefinition>, library_search: bool) -> Vec<crate::ToolDefinition> {
    let runners = tools.iter().filter(|tool| tool.name == crate::agent_scripts::RUN_TOOL || tool.name == crate::workflows::tools::RUN_TOOL).cloned().collect::<Vec<_>>();
    let mut read = crate::catalog::restrict_tool_access(tools, crate::ToolAccess::ReadOnly, library_search);
    read.extend(runners);
    read
}

/// The tools of a run that is not a task's: `wait_ai_task` only makes sense
/// inside one.
pub fn without_task_wait(tools: Vec<crate::ToolDefinition>) -> Vec<crate::ToolDefinition> {
    tools.into_iter().filter(|tool| tool.name != super::waits::WAIT_TOOL).collect()
}

/// The step number `get_ai_task` asks for in full.
pub fn wanted_step(arguments: &Value) -> Option<usize> {
    arguments.get("step").and_then(|value| value.as_u64().or_else(|| value.as_str()?.trim().parse().ok())).map(|number| number as usize)
}

/// What `create_ai_task` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTask {
    pub title: String,
    pub goal: String,
}

pub fn new_task(arguments: &Value) -> Result<NewTask, BackendError> {
    let title = text(arguments, "title").ok_or_else(|| BackendError::invalid_input("Falta title: un título corto de la tarea."))?;
    let goal = text(arguments, "goal").ok_or_else(|| {
        BackendError::invalid_input("Falta goal: el objetivo completo, con todo el contexto de la conversación que la tarea necesita.")
    })?;
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(BackendError::invalid_input(format!("title tiene más de {MAX_TITLE_CHARS} caracteres.")));
    }
    if goal.chars().count() > MAX_GOAL_CHARS {
        return Err(BackendError::invalid_input(format!("goal tiene más de {MAX_GOAL_CHARS} caracteres.")));
    }
    Ok(NewTask { title, goal })
}

/// A correction of `resume_ai_task`: a new goal and/or starting over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replan {
    pub goal: Option<String>,
    pub restart: bool,
}

/// The correction a `resume_ai_task` call asks for, or `None` when it only
/// resumes.
pub fn replan_request(arguments: &Value) -> Result<Option<Replan>, BackendError> {
    let goal = text(arguments, "goal");
    if goal.as_ref().is_some_and(|goal| goal.chars().count() > MAX_GOAL_CHARS) {
        return Err(BackendError::invalid_input(format!("goal tiene más de {MAX_GOAL_CHARS} caracteres.")));
    }
    let restart = arguments.get("restart").and_then(Value::as_bool).unwrap_or(false);
    Ok((goal.is_some() || restart).then_some(Replan { goal, restart }))
}

/// The extra instructions of `review_ai_task`.
pub fn review_instructions(arguments: &Value) -> Option<String> {
    text(arguments, "instructions")
}

/// The id of the step a call names by its number in `step`, when it names one.
pub fn step_argument(task: &AiTask, arguments: &Value) -> Result<Option<String>, BackendError> {
    let Some(value) = arguments.get("step").filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let number = wanted_step(&json!({ "step": value }))
        .ok_or_else(|| BackendError::invalid_input("step es el número del paso (1, 2, 3…)."))?;
    task.steps
        .get(number.wrapping_sub(1))
        .map(|step| Some(step.id.clone()))
        .ok_or_else(|| BackendError::invalid_input(format!("La tarea tiene {} pasos: no hay paso {number}.", task.steps.len())))
}

fn step_number(task: &AiTask, step_id: &str) -> usize {
    task.steps.iter().position(|step| step.id == step_id).map_or(0, |index| index + 1)
}

/// What `pause_ai_task` asks for: pause now, or mark a step to pause before
/// it (`clear` takes the mark off).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PauseRequest {
    Now,
    BeforeStep { step_id: String, pause: bool },
}

pub fn pause_request(task: &AiTask, arguments: &Value) -> Result<PauseRequest, BackendError> {
    let clear = arguments.get("clear").and_then(Value::as_bool).unwrap_or(false);
    match step_argument(task, arguments)? {
        Some(step_id) => {
            let mut check = task.clone();
            check.set_pause_before(&step_id, !clear)?;
            Ok(PauseRequest::BeforeStep { step_id, pause: !clear })
        }
        None if clear => Err(BackendError::invalid_input("Para sacar una pausa pasá el número de step.")),
        None => {
            check_pausable(task)?;
            Ok(PauseRequest::Now)
        }
    }
}

pub fn check_pausable(task: &AiTask) -> Result<(), BackendError> {
    if task.status.is_pausable() {
        Ok(())
    } else {
        Err(BackendError::invalid_input(format!(
            "La tarea está {}: solo se pausa una tarea que está trabajando o esperando una aprobación. Para que pare más adelante, pasá step.",
            task.status.label().to_lowercase()
        )))
    }
}

pub fn pause_summary(task: &AiTask, request: &PauseRequest) -> String {
    match request {
        PauseRequest::Now => format!("Pausar ahora la Tarea IA «{}»; sigue desde el mismo paso cuando la reanudes.", task.title),
        PauseRequest::BeforeStep { step_id, pause: true } => {
            format!("Pausar la Tarea IA «{}» cuando llegue al paso {}, antes de hacerlo.", task.title, step_number(task, step_id))
        }
        PauseRequest::BeforeStep { step_id, pause: false } => {
            format!("Sacar la pausa antes del paso {} de la Tarea IA «{}».", step_number(task, step_id), task.title)
        }
    }
}

/// What `edit_ai_task_step` changes of a step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepEdit {
    pub step_id: String,
    pub title: Option<String>,
    pub detail: Option<String>,
}

pub fn step_edit(task: &AiTask, arguments: &Value) -> Result<StepEdit, BackendError> {
    let step_id = step_argument(task, arguments)?.ok_or_else(|| BackendError::invalid_input("Falta step: el número del paso a cambiar."))?;
    let title = text(arguments, "title");
    let detail = text(arguments, "detail");
    if detail.as_ref().is_some_and(|detail| detail.chars().count() > MAX_STEP_DETAIL_CHARS) {
        return Err(BackendError::invalid_input(format!("detail tiene más de {MAX_STEP_DETAIL_CHARS} caracteres.")));
    }
    let mut check = task.clone();
    check.edit_step(&step_id, title.as_deref(), detail.as_deref())?;
    Ok(StepEdit { step_id, title, detail })
}

pub fn edit_summary(task: &AiTask, edit: &StepEdit) -> String {
    let number = step_number(task, &edit.step_id);
    let step = task.steps.iter().find(|step| step.id == edit.step_id);
    let running = step.is_some_and(|step| step.status == StepStatus::Running);
    let done = step.is_some_and(|step| step.status == StepStatus::Done);
    let when = if running {
        " El Ejecutor deja lo que está haciendo y vuelve a empezar el paso con el pedido nuevo."
    } else if done {
        " El paso ya estaba hecho: se vuelve a hacer con el pedido nuevo."
    } else {
        ""
    };
    let mut lines = vec![format!("Cambiar el paso {number} de la Tarea IA «{}».{when}", task.title)];
    if let Some(title) = &edit.title {
        lines.push(format!("Título: {}", clipped(title, 200)));
    }
    if let Some(detail) = &edit.detail {
        lines.push(format!("Pedido:\n{}", clipped(detail, 1_500)));
    }
    lines.join("\n")
}

/// What `guide_ai_task` tells the agents: for one step, or the whole task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guidance {
    pub step_id: Option<String>,
    pub text: String,
}

pub fn guidance(task: &AiTask, arguments: &Value) -> Result<Guidance, BackendError> {
    let text = text(arguments, "text").ok_or_else(|| BackendError::invalid_input("Falta text: la indicación para el agente."))?;
    if text.chars().count() > MAX_GUIDANCE_CHARS {
        return Err(BackendError::invalid_input(format!("text tiene más de {MAX_GUIDANCE_CHARS} caracteres.")));
    }
    if !task.status.is_active() && !task.status.is_resumable() {
        return Err(BackendError::invalid_input(format!("La tarea está {}: ya no trabaja.", task.status.label().to_lowercase())));
    }
    Ok(Guidance { step_id: step_argument(task, arguments)?, text })
}

pub fn guidance_summary(task: &AiTask, guidance: &Guidance) -> String {
    let target = match guidance.step_id.as_deref() {
        Some(step_id) => format!("el paso {}", step_number(task, step_id)),
        None => "toda la tarea".to_string(),
    };
    format!("Darle esta indicación al agente de la Tarea IA «{}» para {target}:\n{}", task.title, clipped(&guidance.text, 1_500))
}

/// The task a call names in `task`: by id, or by exact title without
/// caring about case or accents.
pub fn resolve_task<'a>(tasks: &'a [AiTask], arguments: &Value) -> Result<&'a AiTask, BackendError> {
    resolve_task_in(tasks, arguments, None)
}

/// Like [`resolve_task`]; inside a phase of a task (`own`, its id), a call
/// without `task` names that same task.
pub fn resolve_task_in<'a>(tasks: &'a [AiTask], arguments: &Value, own: Option<&str>) -> Result<&'a AiTask, BackendError> {
    let reference = text(arguments, "task")
        .or_else(|| own.map(str::to_string))
        .ok_or_else(|| BackendError::invalid_input("Falta task: el id o el título de la tarea."))?;
    if let Some(task) = tasks.iter().find(|task| task.id == reference) {
        return Ok(task);
    }
    let wanted = fold(&reference);
    let matches = tasks.iter().filter(|task| fold(task.title.trim()) == wanted).collect::<Vec<_>>();
    match matches.as_slice() {
        [task] => Ok(task),
        // A task is kept a week after its last change: an id from older
        // thoughts may name one already deleted.
        [] => Err(BackendError::new(
            BackendErrorCode::NotFound,
            "No hay una tarea con ese id o título: las tareas se borran una semana después de su último cambio, así que si el id viene de un pensamiento viejo ya no existe. Consultá las vigentes con list_ai_tasks y no vuelvas a pedir ese id.",
            false,
        )),
        several => Err(BackendError::invalid_input(format!(
            "Hay {} tareas con ese título; usá su id: {}.",
            several.len(),
            several.iter().map(|task| task.id.as_str()).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// What `list_ai_tasks` returns: every task kept (a week), newest first.
pub fn list_view(tasks: &[AiTask]) -> Value {
    let mut sorted = tasks.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|task| std::cmp::Reverse(task.created_at_ms));
    json!({
        "tasks": sorted.iter().map(|task| {
            let (done, total) = task.progress();
            json!({
                "id": task.id,
                "title": task.title,
                "status": task.status.id(),
                "statusLabel": task.status.label(),
                "steps": format!("{done}/{total}"),
                "phase": task.phase.filter(|_| task.status.is_active()).map(|phase| phase.label()),
                "currentStep": current_step(task),
                "origin": task.origin.label(),
                "approveAll": task.approve_all,
                "waitingFor": waiting_for(task),
            })
        }).collect::<Vec<_>>(),
        "note": "Las tareas se guardan una semana desde que se crean.",
    })
}

/// The step the task works or will work next: «3 de 10 · título».
fn current_step(task: &AiTask) -> Option<String> {
    let index = task.steps.iter().position(|step| step.status != super::StepStatus::Done)?;
    Some(format!("{} de {} · {}", index + 1, task.steps.len(), task.steps[index].title))
}

/// What a task waits for: the person's approval or something to happen.
fn waiting_for(task: &AiTask) -> Option<String> {
    match task.status {
        AiTaskStatus::AwaitingApproval => task.pending.as_ref().map(|pending| pending.title.clone()),
        AiTaskStatus::Waiting => task.wait.as_ref().map(|wait| wait.reason.clone()),
        _ => None,
    }
}

/// What `get_ai_task` returns: the goal, each step with its report (the
/// whole report of `wanted_step`, the rest clipped), the reviews and the
/// result.
pub fn detail_view(task: &AiTask, wanted_step: Option<usize>) -> Value {
    json!({
        "id": task.id,
        "title": task.title,
        "goal": task.goal,
        "status": task.status.id(),
        "statusLabel": task.status.label(),
        "phase": task.phase.map(|phase| phase.label()),
        "origin": task.origin.label(),
        "approveAll": task.approve_all,
        "progress": format!("{}/{}", task.progress().0, task.progress().1),
        "currentStep": current_step(task),
        "steps": task.steps.iter().enumerate().map(|(index, step)| {
            let full = wanted_step == Some(index + 1);
            let report = step.report.as_deref().map(|report| if full { report.to_string() } else { clipped(report, TOOL_REPORT_CHARS) });
            json!({
                "number": index + 1,
                "round": step.round,
                "title": step.title,
                "detail": step.detail,
                "status": step.status.label(),
                "agent": step.agent,
                "report": report,
                "reportChars": step.report.as_deref().map(|report| report.chars().count()),
                "notes": step.notes.iter().map(|note| if full { note.clone() } else { clipped(note, TOOL_REPORT_CHARS) }).collect::<Vec<_>>(),
                "guidance": step.guidance,
                "pauseBefore": step.pause_before,
            })
        }).collect::<Vec<_>>(),
        "note": "Cada informe viene recortado a 3.000 caracteres; get_ai_task con step = número de paso trae ese informe completo.",
        "reviews": task.reviews.iter().map(|review| json!({
            "round": review.round,
            "approved": review.approved,
            "feedback": review.feedback,
        })).collect::<Vec<_>>(),
        "waitingFor": task.pending.as_ref().map(|pending| json!({ "kind": pending.kind, "title": pending.title, "options": pending.options })),
        "wait": task.wait.as_ref().map(|wait| json!({ "reason": wait.reason, "for": wait.wait_for, "deadlineMs": wait.deadline_ms })),
        "guidance": task.guidance,
        "result": task.result,
        "error": task.error,
    })
}

/// The confirmation of `create_ai_task`.
pub fn create_summary(task: &NewTask) -> String {
    format!(
        "Crear la Tarea IA «{}»: el Planificador arma el plan, el Ejecutor hace cada paso y el Review lo revisa; la seguís en Tareas IA. «Confirmar todos» aplica sus cambios sin volver a preguntarte.\n\nObjetivo:\n{}",
        task.title,
        clipped(&task.goal, 1_500)
    )
}

pub fn cancel_summary(task: &AiTask) -> String {
    format!("Cancelar la Tarea IA «{}» ({}).", task.title, task.status.label().to_lowercase())
}

pub fn resume_summary(task: &AiTask, replan: Option<&Replan>) -> String {
    if let Some(replan) = replan {
        let (done, _) = task.progress();
        let title = &task.title;
        let what = match (replan.restart, replan.goal.is_some()) {
            (true, true) => format!("Reiniciar desde cero la Tarea IA «{title}» con el objetivo nuevo"),
            (true, false) => format!("Reiniciar desde cero la Tarea IA «{title}» con el mismo objetivo"),
            (false, _) if done > 0 => format!("Corregir el objetivo de la Tarea IA «{title}» y planificar lo que falta, conservando los {done} pasos hechos"),
            (false, _) => format!("Corregir el objetivo de la Tarea IA «{title}» y volver a planificarla"),
        };
        let stop = if task.status.is_active() { " (se detiene lo que está haciendo ahora)" } else { "" };
        return match replan.goal.as_deref() {
            Some(goal) => format!("{what}{stop}.\n\nObjetivo nuevo:\n{}", clipped(goal, 1_500)),
            None => format!("{what}{stop}."),
        };
    }
    if let (AiTaskStatus::Waiting, Some(wait)) = (task.status, task.wait.as_ref()) {
        return format!("Seguir la Tarea IA «{}» sin esperar más «{}».", task.title, wait.reason);
    }
    let (done, total) = task.progress();
    format!("Reanudar la Tarea IA «{}» desde donde quedó ({done} de {total} pasos hechos).", task.title)
}

pub fn review_summary(task: &AiTask, instructions: Option<&str>) -> String {
    match instructions {
        Some(instructions) => format!("Volver a revisar la Tarea IA «{}»: {}", task.title, clipped(instructions, 500)),
        None => format!("Volver a revisar la Tarea IA «{}».", task.title),
    }
}

pub fn delete_summary(task: &AiTask) -> String {
    format!("Borrar la Tarea IA «{}» y su historial.", task.title)
}

/// Why a task cannot be resumed, reviewed or cancelled now. A correction
/// (`goal` or `restart`) applies in any state: a task at work stops first.
pub fn check_resumable(task: &AiTask, replan: Option<&Replan>) -> Result<(), BackendError> {
    if replan.is_some() || task.status.is_resumable() {
        Ok(())
    } else {
        Err(BackendError::invalid_input(format!(
            "La tarea está {}: solo se reanuda tal cual una tarea fallida, cancelada, interrumpida o que espera. Para corregir su objetivo pasá goal (o restart para empezarla de nuevo), en cualquier estado.",
            task.status.label().to_lowercase()
        )))
    }
}

pub fn check_reviewable(task: &AiTask) -> Result<(), BackendError> {
    if task.status.is_active() {
        return Err(BackendError::invalid_input("La tarea todavía está trabajando: esperá a que termine o cancelala."));
    }
    if task.steps.iter().all(|step| step.status != StepStatus::Done) {
        return Err(BackendError::invalid_input("La tarea no tiene pasos hechos para revisar; reanudala."));
    }
    Ok(())
}

pub fn check_cancellable(task: &AiTask) -> Result<(), BackendError> {
    if task.status.is_active() || task.status == AiTaskStatus::Paused {
        Ok(())
    } else {
        Err(BackendError::invalid_input(format!("La tarea ya está {}.", task.status.label().to_lowercase())))
    }
}
