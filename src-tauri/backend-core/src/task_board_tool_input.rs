//! Agent tools that run the board's own actions.
//!
//! Each tool becomes the same [`TaskBoardIntent`] the interface sends, so the
//! assistant follows the board's rules: the running time, the
//! projects of the board, dependencies without cycles, subtasks that follow
//! their task, the steps of a workflow. The model names tickets, boards and
//! workflows by the ids the read tools return.

use serde_json::{json, Value};

use crate::error::BackendError;
use crate::task_board_actions::{board_plan, board_projects};
use crate::task_board_plan::{
    anchor_on_weekday, clock, date_range, division_title, division_with_offset, effective_sprint_anchor, fold,
    hours_label, month_long, next_sprint, sprint_at, sprint_title, weekday_long, SprintAnchorDto, SprintRestart,
    TaskBoardPlanDto,
};
use crate::task_management_view::ManagementViewDto;
use crate::task_manager_tools::{TaskBoardDto, TaskManagerLibrarySnapshotDto, TaskState, TaskTicketDto};
use crate::task_manager_ui::{TaskBoardIntent, DEFAULT_CONTEXT_TAG};
use crate::task_workflow::{workflow_view, TaskWorkflowNodeKind};

/// Tools that change the board through its own actions; each asks for
/// confirmation.
pub const TASK_BOARD_ACTION_TOOLS: [&str; 17] = [
    "set_task_time",
    "set_task_project",
    "start_task_timer",
    "pause_task_timer",
    "set_task_block_note",
    "set_task_dependencies",
    "toggle_task_subtask",
    "change_task_state",
    "archive_task",
    "restore_task",
    "move_task_board",
    "set_task_workflow",
    "advance_task_workflow",
    "duplicate_task",
    "add_task_board_project",
    "remove_task_board_project",
    "update_task_board_calendar",
];

/// Reads of a board's settings and plan, and of the workflows.
pub const TASK_BOARD_READ_TOOLS: [&str; 3] = ["get_task_board_settings", "get_task_board_plan", "get_task_workflow"];

pub fn is_task_board_action_tool(name: &str) -> bool {
    TASK_BOARD_ACTION_TOOLS.contains(&name)
}

pub fn is_task_board_read_tool(name: &str) -> bool {
    TASK_BOARD_READ_TOOLS.contains(&name)
}

/// What a tool asks of the board: its intents, and a title the copy of a
/// duplicate takes afterwards.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardToolPlan {
    pub intents: Vec<TaskBoardIntent>,
    pub rename_copy_to: Option<String>,
    /// The confirmation the person reads, naming tickets by their title.
    pub summary: String,
}

fn invalid(message: impl Into<String>) -> BackendError {
    BackendError::invalid_input(message)
}

fn text(arguments: &Value, name: &str) -> String {
    arguments.get(name).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string()
}

fn required(arguments: &Value, name: &str) -> Result<String, BackendError> {
    Some(text(arguments, name))
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid(format!("Falta {name}; consultalo con las herramientas de lectura antes de cambiar el tablero.")))
}

fn strings(arguments: &Value, name: &str) -> Option<Vec<String>> {
    arguments.get(name).and_then(Value::as_array).map(|values| {
        values
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect()
    })
}

fn number(arguments: &Value, name: &str) -> Result<Option<f64>, BackendError> {
    match arguments.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map(Some)
            .ok_or_else(|| invalid(format!("{name} debe ser un número de horas mayor o igual a 0."))),
    }
}

fn find_ticket<'a>(snapshot: &'a TaskManagerLibrarySnapshotDto, id: &str) -> Result<&'a TaskTicketDto, BackendError> {
    snapshot
        .tickets
        .iter()
        .find(|ticket| ticket.summary.ticket_id == id)
        .filter(|ticket| !ticket.summary.logical_path.is_empty())
        .ok_or_else(|| invalid("El ticket no existe o no está a tu alcance; buscalo con search_task_tickets."))
}

fn board<'a>(snapshot: &'a TaskManagerLibrarySnapshotDto, reference: &str) -> Result<&'a TaskBoardDto, BackendError> {
    snapshot
        .boards
        .iter()
        .find(|board| board.board_id == reference || fold(&board.name) == fold(reference))
        .ok_or_else(|| invalid("El tablero no existe o no está a tu alcance; consultalo con get_task_manager_options."))
}

fn quoted(names: &[String]) -> String {
    let quoted = names.iter().map(|name| format!("«{name}»")).collect::<Vec<_>>();
    match quoted.as_slice() {
        [] => String::new(),
        [single] => single.clone(),
        [rest @ .., last] => format!("{} y {last}", rest.join(", ")),
    }
}

const DAY_PREFIXES: [&str; 7] = ["lu", "ma", "mi", "ju", "vi", "sa", "do"];

/// 0 is Monday; accepts «lunes», «lun», «Lu»…
fn weekday_index(value: &str) -> Option<usize> {
    let folded = fold(value);
    DAY_PREFIXES.iter().position(|prefix| folded.starts_with(prefix))
}

/// «09:00» or «9:30» in minutes since midnight.
fn minutes(value: &str) -> Result<u16, BackendError> {
    let (hours, minutes) = value.trim().split_once(':').unwrap_or((value.trim(), "0"));
    let hours = hours.parse::<u16>().ok().filter(|hours| *hours <= 24);
    let minutes = minutes.parse::<u16>().ok().filter(|minutes| *minutes < 60);
    match (hours, minutes) {
        (Some(hours), Some(minutes)) if hours * 60 + minutes <= 24 * 60 => Ok(hours * 60 + minutes),
        _ => Err(invalid(format!("«{value}» no es una hora HH:MM."))),
    }
}

fn month_number(value: &Value) -> Result<u8, BackendError> {
    if let Some(number) = value.as_u64().filter(|number| (1..=12).contains(number)) {
        return Ok(number as u8);
    }
    let name = value.as_str().map(fold).unwrap_or_default();
    (1..=12)
        .find(|month| fold(month_long(*month as i8)).starts_with(&name) && name.len() >= 3)
        .map(|month| month as u8)
        .ok_or_else(|| invalid("yearStartMonth es un mes de 1 a 12 o su nombre."))
}

/// The sprint the tool fixes: `Some(None)` goes back to the calculated ones
/// and `None` leaves them as they are. What it does not say keeps the number
/// the calendar gives to that date and how the board restarts them.
fn sprint_anchor_from(plan: &TaskBoardPlanDto, arguments: &Value) -> Result<Option<Option<SprintAnchorDto>>, BackendError> {
    let date = arguments.get("sprintStartDate").and_then(Value::as_str).map(str::trim).filter(|date| !date.is_empty());
    let number = arguments.get("sprintNumber").filter(|number| !number.is_null());
    let restart = arguments.get("sprintRestart").filter(|restart| !restart.is_null());
    let Some(date) = date else {
        if number.is_some() {
            return Err(invalid("sprintNumber necesita sprintStartDate: el día en que empieza ese sprint."));
        }
        let Some(restart) = restart else { return Ok(None) };
        let anchor = plan
            .sprint_anchor
            .clone()
            .ok_or_else(|| invalid("sprintRestart necesita sprintStartDate: el día en que empieza un sprint."))?;
        return Ok(Some(Some(SprintAnchorDto { restart: sprint_restart(restart)?, ..anchor })));
    };
    if fold(date) == "auto" {
        return Ok(Some(None));
    }
    let start = date
        .parse::<jiff::civil::Date>()
        .map_err(|_| invalid(format!("«{date}» no es una fecha AAAA-MM-DD.")))?;
    let calculated = effective_sprint_anchor(plan, start);
    Ok(Some(Some(SprintAnchorDto {
        date: start.to_string(),
        number: match number {
            Some(number) => number
                .as_u64()
                .and_then(|number| u32::try_from(number).ok())
                .ok_or_else(|| invalid("sprintNumber es un número desde 1."))?,
            None => sprint_at(plan, start).number.max(1),
        },
        restart: restart.map(sprint_restart).transpose()?.unwrap_or(calculated.restart),
    })))
}

fn sprint_restart(value: &Value) -> Result<SprintRestart, BackendError> {
    serde_json::from_value(value.clone()).map_err(|_| invalid("sprintRestart es never, year o division."))
}

/// The calendar with the fields the tool sends, and the changes in words.
fn calendar_from(current: &TaskBoardPlanDto, arguments: &Value) -> Result<(TaskBoardPlanDto, Vec<String>), BackendError> {
    let mut plan = current.clone();
    let mut changes = Vec::new();
    if let Some(start) = arguments.get("workdayStart").and_then(Value::as_str) {
        plan.day_start_minutes = minutes(start)?;
    }
    if let Some(end) = arguments.get("workdayEnd").and_then(Value::as_str) {
        plan.day_end_minutes = minutes(end)?;
    }
    if (plan.day_start_minutes, plan.day_end_minutes) != (current.day_start_minutes, current.day_end_minutes) {
        changes.push(format!("jornada {}–{}", clock(plan.day_start_minutes), clock(plan.day_end_minutes)));
    }
    if let Some(days) = strings(arguments, "workDays") {
        let mut work_days = [false; 7];
        for day in &days {
            let index = weekday_index(day).ok_or_else(|| invalid(format!("«{day}» no es un día de la semana.")))?;
            work_days[index] = true;
        }
        plan.work_days = work_days;
        if work_days != current.work_days {
            let names = (0..7).filter(|index| work_days[*index]).map(weekday_long).collect::<Vec<_>>();
            changes.push(format!("días {}", names.join(", ")));
        }
    }
    if let Some(weeks) = arguments.get("sprintWeeks") {
        plan.sprint_weeks = weeks
            .as_u64()
            .filter(|weeks| (1..=8).contains(weeks))
            .ok_or_else(|| invalid("sprintWeeks va de 1 a 8."))? as u8;
        if plan.sprint_weeks != current.sprint_weeks {
            changes.push(format!("sprints de {} semana{}", plan.sprint_weeks, if plan.sprint_weeks == 1 { "" } else { "s" }));
        }
    }
    if let Some(day) = arguments.get("sprintStartDay").and_then(Value::as_str) {
        let index = weekday_index(day).filter(|index| *index <= 4).ok_or_else(|| invalid("sprintStartDay va de lunes a viernes."))?;
        plan.sprint_start_weekday = index as u8;
        plan.sprint_anchor = current.sprint_anchor.as_ref().map(|anchor| anchor_on_weekday(anchor, index as u8));
        if (plan.sprint_start_weekday, &plan.sprint_anchor) != (current.sprint_start_weekday, &current.sprint_anchor) {
            changes.push(format!("sprints desde el {}", weekday_long(index)));
        }
    }
    if let Some(anchor) = sprint_anchor_from(&plan, arguments)? {
        if anchor != current.sprint_anchor {
            changes.push(match &anchor {
                None => "sprints calculados desde el comienzo del año".to_string(),
                Some(anchor) => format!(
                    "sprint {} desde el {}, numeración {}",
                    anchor.number,
                    anchor.date,
                    match anchor.restart {
                        SprintRestart::Never => "que sigue de largo",
                        SprintRestart::Year => "que se reinicia cada año",
                        SprintRestart::Division => "que se reinicia cada división",
                    }
                ),
            });
        }
        plan.sprint_anchor = anchor;
    }
    if let Some(count) = arguments.get("divisionsPerYear") {
        plan.divisions_per_year = count
            .as_u64()
            .filter(|count| (1..=12).contains(count))
            .ok_or_else(|| invalid("divisionsPerYear va de 1 a 12."))? as u8;
        if plan.divisions_per_year != current.divisions_per_year {
            changes.push(format!("{} divisiones por año", plan.divisions_per_year));
        }
    }
    if let Some(prefix) = arguments.get("divisionPrefix").and_then(Value::as_str) {
        plan.division_prefix = prefix.trim().to_string();
        if plan.division_prefix != current.division_prefix {
            changes.push(format!("prefijo «{}»", plan.division_prefix));
        }
    }
    if let Some(month) = arguments.get("yearStartMonth") {
        plan.year_start_month = month_number(month)?;
        if plan.year_start_month != current.year_start_month {
            changes.push(format!("año desde {}", month_long(plan.year_start_month as i8)));
        }
    }
    plan.validate()?;
    Ok((plan, changes))
}

/// Turns a board tool into the board's intents and its confirmation text.
pub fn board_tool_plan(
    name: &str,
    arguments: &Value,
    snapshot: &TaskManagerLibrarySnapshotDto,
) -> Result<BoardToolPlan, BackendError> {
    let one = |intent: TaskBoardIntent, summary: String| BoardToolPlan { intents: vec![intent], rename_copy_to: None, summary };
    let none = |summary: String| BoardToolPlan { intents: Vec::new(), rename_copy_to: None, summary };
    let task = || -> Result<&TaskTicketDto, BackendError> { find_ticket(snapshot, &required(arguments, "ticketId")?) };
    let path = |ticket: &TaskTicketDto| ticket.summary.logical_path.clone();
    let title = |ticket: &TaskTicketDto| ticket.summary.title.clone();
    Ok(match name {
        "set_task_time" => {
            let ticket = task()?;
            let estimated = number(arguments, "estimatedHours")?;
            let dedicated = number(arguments, "dedicatedHours")?;
            if estimated.is_none() && dedicated.is_none() {
                return Err(invalid("set_task_time necesita estimatedHours, dedicatedHours o ambos."));
            }
            let mut parts = Vec::new();
            if let Some(hours) = estimated {
                parts.push(if hours > 0.0 { format!("estimado {} h", hours_label(hours)) } else { "sin estimación".to_string() });
            }
            if let Some(hours) = dedicated {
                parts.push(format!("dedicado {} h", hours_label(hours)));
            }
            one(
                TaskBoardIntent::SetTaskTime { task_path: path(ticket), estimated_hours: estimated, dedicated_hours: dedicated },
                format!("Cambiar el tiempo de «{}»: {}.", title(ticket), parts.join(", ")),
            )
        }
        "set_task_project" => {
            let ticket = task()?;
            let project = text(arguments, "project");
            let summary = if project.is_empty() {
                format!("Quitar el proyecto de «{}».", title(ticket))
            } else {
                let exists = board_projects(snapshot, &ticket.summary.board_id)
                    .iter()
                    .any(|candidate| fold(&candidate.name) == fold(&project));
                format!(
                    "Poner «{}» en el proyecto «{project}»{}.",
                    title(ticket),
                    if exists { "" } else { " (se crea en el tablero)" }
                )
            };
            one(TaskBoardIntent::SetTaskProject { task_path: path(ticket), project }, summary)
        }
        "start_task_timer" => {
            let ticket = task()?;
            one(
                TaskBoardIntent::StartTask { task_path: path(ticket) },
                format!("Iniciar «{}»: pasa a En progreso y empieza a contar el tiempo.", title(ticket)),
            )
        }
        "pause_task_timer" => {
            let ticket = task()?;
            one(
                TaskBoardIntent::PauseTask { task_path: path(ticket) },
                format!("Pausar «{}»: vuelve a Pendiente y suma el tiempo corrido a lo dedicado.", title(ticket)),
            )
        }
        "set_task_block_note" => {
            let ticket = task()?;
            let note = text(arguments, "note");
            let summary = if note.is_empty() {
                format!("Quitar el motivo de bloqueo de «{}».", title(ticket))
            } else {
                format!("Poner como motivo de bloqueo de «{}»: «{note}».", title(ticket))
            };
            one(TaskBoardIntent::SetBlockNote { task_path: path(ticket), note }, summary)
        }
        "set_task_dependencies" => {
            let ticket = task()?;
            let ids = strings(arguments, "dependsOnTicketIds").ok_or_else(|| invalid("Falta dependsOnTicketIds (puede ser una lista vacía)."))?;
            let dependencies = ids.iter().map(|id| find_ticket(snapshot, id)).collect::<Result<Vec<_>, _>>()?;
            let summary = if dependencies.is_empty() {
                format!("Quitar las dependencias de «{}».", title(ticket))
            } else {
                let names = dependencies.iter().map(|dependency| dependency.summary.title.clone()).collect::<Vec<_>>();
                format!("Hacer que «{}» empiece después de {}.", title(ticket), quoted(&names))
            };
            one(
                TaskBoardIntent::SetDependencies {
                    task_path: path(ticket),
                    dependency_paths: dependencies.iter().map(|dependency| path(dependency)).collect(),
                },
                summary,
            )
        }
        "toggle_task_subtask" => {
            let ticket = task()?;
            if ticket.summary.parent_ticket_id.is_none() {
                return Err(invalid("toggle_task_subtask es para subtareas; para una tarea usá change_task_state."));
            }
            let done = arguments.get("done").and_then(Value::as_bool).ok_or_else(|| invalid("Falta done (true o false)."))?;
            let label = if done { "hecha" } else { "pendiente" };
            if (ticket.summary.state == TaskState::Completed) == done {
                none(format!("La subtarea «{}» ya está {label}.", title(ticket)))
            } else {
                one(
                    TaskBoardIntent::ToggleSubtask { task_path: path(ticket) },
                    format!("Marcar la subtarea «{}» como {label}.", title(ticket)),
                )
            }
        }
        "change_task_state" => {
            let ticket = task()?;
            let state = serde_json::from_value::<TaskState>(arguments.get("state").cloned().unwrap_or(Value::Null))
                .map_err(|_| invalid("state no es un estado permitido."))?;
            one(
                TaskBoardIntent::ChangeState { task_path: path(ticket), state },
                format!("Cambiar el estado de «{}» a {}.", title(ticket), state.label()),
            )
        }
        "archive_task" => {
            let ticket = task()?;
            one(TaskBoardIntent::FinishTask { task_path: path(ticket) }, format!("Finalizar «{}».", title(ticket)))
        }
        "restore_task" => {
            let ticket = task()?;
            one(
                TaskBoardIntent::RestoreTasks { task_paths: vec![path(ticket)] },
                format!("Recuperar «{}» como pendiente.", title(ticket)),
            )
        }
        "move_task_board" => {
            let ticket = task()?;
            let target = board(snapshot, &required(arguments, "boardId")?)?;
            if ticket.summary.parent_ticket_id.is_some() {
                return Err(invalid("Las subtareas cambian de tablero con su tarea."));
            }
            if target.board_id == ticket.summary.board_id {
                return Ok(none(format!("«{}» ya está en el tablero «{}».", title(ticket), target.name)));
            }
            one(
                TaskBoardIntent::MoveTaskToBoard { task_path: path(ticket), board: target.board_id.clone() },
                format!("Mover «{}» al tablero «{}»; sus subtareas van con ella.", title(ticket), target.name),
            )
        }
        "set_task_workflow" => {
            let ticket = task()?;
            let id = text(arguments, "workflowId");
            let restarts = if ticket.workflow.is_some() { " (se pierde el avance del que tenía)" } else { "" };
            let summary = if id.is_empty() {
                format!("Quitar el workflow de «{}»{restarts}.", title(ticket))
            } else {
                let workflow = snapshot
                    .config
                    .workflows
                    .iter()
                    .find(|workflow| workflow.id == id)
                    .ok_or_else(|| invalid("El workflow no existe; consultalo con get_task_workflow."))?;
                format!("Iniciar el workflow «{}» en «{}»{restarts}.", workflow.name, title(ticket))
            };
            one(TaskBoardIntent::SetTaskWorkflow { task_path: path(ticket), workflow_id: id }, summary)
        }
        "advance_task_workflow" => {
            let ticket = task()?;
            let state = ticket
                .workflow
                .as_ref()
                .ok_or_else(|| invalid("El ticket no tiene workflow; se lo pone set_task_workflow."))?;
            let workflow = snapshot.config.workflows.iter().find(|workflow| workflow.id == state.workflow_id);
            let label = |id: &str| workflow.and_then(|workflow| workflow.node(id)).map(|node| node.label.clone());
            let current = state.current.as_deref().and_then(label).unwrap_or_else(|| "sin paso actual".to_string());
            let (step, branch) = (text(arguments, "stepId"), text(arguments, "branch"));
            if !step.is_empty() {
                let target = label(&step).ok_or_else(|| invalid("El paso no existe; consultalo con get_task_workflow."))?;
                one(
                    TaskBoardIntent::GoToWorkflowStep { task_path: path(ticket), step_id: step },
                    format!("Llevar «{}» al paso «{target}» de su workflow (está en «{current}»).", title(ticket)),
                )
            } else if !branch.is_empty() {
                let summary = format!("Responder «{branch}» en «{current}», del workflow de «{}».", title(ticket));
                one(TaskBoardIntent::AdvanceWorkflow { task_path: path(ticket), branch: Some(branch) }, summary)
            } else {
                one(
                    TaskBoardIntent::AdvanceWorkflow { task_path: path(ticket), branch: None },
                    format!("Completar el paso «{current}» del workflow de «{}».", title(ticket)),
                )
            }
        }
        "duplicate_task" => {
            let ticket = task()?;
            let rename = Some(text(arguments, "title")).filter(|title| !title.is_empty());
            let copy = rename.clone().unwrap_or_else(|| format!("{} (copia)", title(ticket)));
            BoardToolPlan {
                intents: vec![TaskBoardIntent::DuplicateTask { task_path: path(ticket) }],
                rename_copy_to: rename,
                summary: format!(
                    "Duplicar «{}» como «{copy}», sin horas, con el mismo proyecto y dependencias y sus subtareas sin marcar.",
                    title(ticket)
                ),
            }
        }
        "add_task_board_project" | "remove_task_board_project" => {
            let board = board(snapshot, &required(arguments, "boardId")?)?;
            let project = required(arguments, "name")?;
            let (intent, summary) = match name {
                "add_task_board_project" => (
                    TaskBoardIntent::AddBoardProject { board: board.name.clone(), name: project.clone(), color: text(arguments, "color") },
                    format!("Agregar el proyecto «{project}» al tablero «{}».", board.name),
                ),
                _ => (
                    TaskBoardIntent::RemoveBoardProject { board: board.name.clone(), name: project.clone() },
                    format!("Eliminar el proyecto «{project}» del tablero «{}»: sus tareas quedan sin proyecto.", board.name),
                ),
            };
            one(intent, summary)
        }
        "update_task_board_calendar" => {
            let board = board(snapshot, &required(arguments, "boardId")?)?;
            let (plan, changes) = calendar_from(&board_plan(snapshot, &board.board_id), arguments)?;
            if changes.is_empty() {
                return Ok(none(format!("El calendario del tablero «{}» ya es ese.", board.name)));
            }
            one(
                TaskBoardIntent::UpdateBoard {
                    previous_name: board.name.clone(),
                    name: board.name.clone(),
                    color: board.color.clone(),
                    activity_hours_per_day: plan.hours_per_day(),
                    contexto: board.context.clone().unwrap_or_else(|| DEFAULT_CONTEXT_TAG.to_string()),
                    plan: Some(plan),
                },
                format!("Cambiar el calendario del tablero «{}»: {}.", board.name, changes.join(", ")),
            )
        }
        _ => return Err(invalid("La herramienta no corresponde a una acción del tablero.")),
    })
}

fn open(ticket: &TaskTicketDto) -> bool {
    !ticket.summary.state.is_archived()
}

/// `get_task_board_settings`: calendar, projects and columns of a
/// board, with the dates of `today`.
pub fn board_settings_for_agent(
    snapshot: &TaskManagerLibrarySnapshotDto,
    board_reference: &str,
    today: jiff::civil::Date,
) -> Result<Value, BackendError> {
    let board = board(snapshot, board_reference)?;
    let plan = board_plan(snapshot, &board.board_id);
    let tickets = snapshot
        .tickets
        .iter()
        .filter(|ticket| ticket.summary.board_id == board.board_id && open(ticket))
        .collect::<Vec<_>>();
    let sprint = sprint_at(&plan, today);
    let next = next_sprint(&plan, today);
    let division = division_with_offset(&plan, today, 0);
    let next_division = division_with_offset(&plan, today, 1);
    Ok(json!({
        "boardId": board.board_id,
        "name": board.name,
        "context": board.context.clone().unwrap_or_else(|| DEFAULT_CONTEXT_TAG.to_string()),
        "calendar": {
            "workday": format!("{}–{}", clock(plan.day_start_minutes), clock(plan.day_end_minutes)),
            "hoursPerDay": plan.hours_per_day(),
            "workDays": (0..7).filter(|index| plan.work_days[*index]).map(weekday_long).collect::<Vec<_>>(),
            "sprintWeeks": plan.sprint_weeks,
            "sprintStartDay": weekday_long(sprint.start.weekday().to_monday_zero_offset() as usize),
            "sprintRestart": effective_sprint_anchor(&plan, today).restart,
            "currentSprint": format!("{} · {}", sprint_title(&plan, &sprint), date_range(sprint.start, sprint.end)),
            "currentSprintStart": sprint.start.to_string(),
            "nextSprint": format!("{} · {}", sprint_title(&plan, &next), date_range(next.start, next.end)),
            "divisionsPerYear": plan.divisions_per_year,
            "divisionPrefix": plan.division_prefix,
            "yearStartMonth": month_long(plan.year_start_month as i8),
            "currentDivision": format!("{} · {}", division_title(&plan, &division), date_range(division.start, division.end)),
            "nextDivision": format!("{} · {}", division_title(&plan, &next_division), date_range(next_division.start, next_division.end)),
        },
        "projects": board_projects(snapshot, &board.board_id).iter().map(|project| json!({
            "name": project.name,
            "color": project.color,
            "openTasks": tickets.iter().filter(|ticket| ticket.project.as_deref().is_some_and(|name| fold(name) == fold(&project.name))).count(),
        })).collect::<Vec<_>>(),
        "states": TaskState::COLUMNS.iter().map(|state| json!({
            "state": state,
            "column": state.label(),
            "tasks": snapshot.tickets.iter().filter(|ticket| {
                ticket.summary.board_id == board.board_id && ticket.summary.parent_ticket_id.is_none() && ticket.summary.state == *state
            }).count(),
        })).collect::<Vec<_>>(),
    }))
}

/// `get_task_workflow`: the workflow templates with their steps and, with a
/// ticket, where it is in its own and what can be done next.
pub fn workflow_for_agent(
    snapshot: &TaskManagerLibrarySnapshotDto,
    arguments: &Value,
    local_time_of: &dyn Fn(i64) -> jiff::civil::DateTime,
) -> Result<Value, BackendError> {
    let mut result = json!({
        "workflows": snapshot.config.workflows.iter().map(|workflow| json!({
            "workflowId": workflow.id,
            "name": workflow.name,
            "steps": workflow.nodes.iter().map(|node| json!({
                "stepId": node.id,
                "label": node.label,
                "decision": node.kind == TaskWorkflowNodeKind::Decision,
                "options": node.branches.iter().map(|branch| branch.label.clone()).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    let ticket_id = text(arguments, "ticketId");
    if !ticket_id.is_empty() {
        let ticket = find_ticket(snapshot, &ticket_id)?;
        let view = workflow_view(
            &snapshot.config.workflows,
            ticket.workflow.as_ref(),
            &ticket.summary.logical_path,
            &ticket.summary.title,
            local_time_of,
        );
        result["ticket"] = json!({
            "ticketId": ticket_id,
            "title": view.task_title,
            "workflowId": view.workflow_id,
            "workflow": view.name,
            "status": view.status,
            "message": view.message,
            "currentStep": view.current_label,
            "question": view.question,
            "options": view.actions.iter().map(|action| json!({ "label": action.label, "branch": action.branch })).collect::<Vec<_>>(),
            "history": view.history,
        });
    }
    Ok(result)
}

/// `get_task_board_plan`: what Management shows, in words: the range, the
/// KPIs, the critical path and each planned task with its dates.
pub fn board_plan_for_agent(view: &ManagementViewDto, snapshot: &TaskManagerLibrarySnapshotDto) -> Value {
    let ticket_id = |path: &str| {
        snapshot
            .tickets
            .iter()
            .find(|ticket| ticket.summary.logical_path == path)
            .map(|ticket| ticket.summary.ticket_id.clone())
            .unwrap_or_default()
    };
    if view.empty {
        return json!({ "empty": true, "message": view.empty_label });
    }
    json!({
        "range": format!("{} · {}", view.range.title, view.range.subtitle),
        "division": view.divisions.title,
        "kpis": view.kpis.iter().map(|kpi| json!({ "label": kpi.label, "value": kpi.value, "detail": kpi.sub })).collect::<Vec<_>>(),
        "criticalPath": view.critical_path,
        "hoursPerDay": view.hours_per_day,
        "tasks": view.table.rows.iter().map(|row| json!({
            "letter": row.letter,
            "ticketId": ticket_id(&row.task_path),
            "title": row.title,
            "column": row.state_label,
            "remaining": row.remaining,
            "unestimated": row.unestimated_note,
            "dependsOn": row.predecessors,
            "start": row.start_label,
            "waitsFor": row.wait_label,
            "end": row.end_label,
            "lateStart": row.late_start_label,
            "slack": row.slack_label,
            "critical": row.critical,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_summary_reads_the_only_or_the_default_board() {
        let board = |id: &str, name: &str| crate::task_manager_tools::TaskBoardDto {
            library_id: "library-a".into(),
            board_id: id.into(),
            name: name.into(),
            color: "#4FD1C5".into(),
            context: None,
            revision: 1,
            order: 0,
        };
        assert_eq!(super::summary_board_id(&[board("b1", "Trabajo")], None).expect("only"), "b1");
        let boards = [board("default", "General"), board("b2", "Casa")];
        assert_eq!(super::summary_board_id(&boards, None).expect("default"), "default");
        assert_eq!(super::summary_board_id(&boards, Some("casa")).expect("by name"), "b2");
        let error = super::summary_board_id(&[board("b1", "Trabajo"), board("b2", "Casa")], None).expect_err("ambiguous");
        assert!(error.message.contains("Trabajo (b1)"));
    }
    use super::*;
    use crate::task_manager_tools::{TaskManagerConfigDto, TaskPriority, TaskTicketSummaryDto, TaskWorkflowDto, TaskWorkflowStateDto};

    fn ticket(id: &str, title: &str) -> TaskTicketDto {
        TaskTicketDto {
            summary: TaskTicketSummaryDto {
                library_id: "lib".into(),
                ticket_id: id.into(),
                board_id: "work".into(),
                title: title.into(),
                state: TaskState::Pending,
                priority: TaskPriority::Medium,
                parent_ticket_id: None,
                detail_preview: String::new(),
                revision: 1,
                logical_path: format!("task-manager/tasks/work/{id}.md"),
            },
            content: String::new(),
            tags: vec![],
            dependencies: vec![],
            checklist: vec![],
            start_date: String::new(),
            end_date: String::new(),
            dynamic_end_date: true,
            dedicated_hours: 0.0,
            estimated_hours: 4.0,
            deviation_hours: 0.0,
            order: 10.0,
            context: None,
            related_documents: vec![],
            related_tasks: vec![],
            project: None,
            assignees: vec!["Doris".into()],
            started_at_unix_ms: None,
            closed_at_unix_ms: None,
            block_note: None,
            workflow: None,
        }
    }

    fn snapshot() -> TaskManagerLibrarySnapshotDto {
        let workflow: TaskWorkflowDto = serde_json::from_value(json!({
            "id": "release", "name": "Salida", "start": "check",
            "nodes": [
                {"id": "check", "type": "step", "label": "Validar", "next": "ok"},
                {"id": "ok", "type": "decision", "label": "¿Funciona?", "branches": [{"label": "Sí"}, {"label": "No", "next": "check"}]},
            ],
        }))
        .unwrap();
        let mut child = ticket("a1", "Primer paso");
        child.summary.parent_ticket_id = Some("a".into());
        let mut review = ticket("b", "Revisión");
        review.workflow = Some(TaskWorkflowStateDto::start(&workflow));
        let board = |id: &str, name: &str, order: u32| TaskBoardDto {
            library_id: "lib".into(),
            board_id: id.into(),
            name: name.into(),
            color: "#6C8EFF".into(),
            context: Some("#Laboral".into()),
            revision: 1,
            order,
        };
        TaskManagerLibrarySnapshotDto {
            library_id: "lib".into(),
            users: vec![],
            boards: vec![board("work", "work", 0), board("home", "Casa", 1)],
            tickets: vec![ticket("a", "Informe"), review, child],
            comments: vec![],
            generation: 1,
            config: TaskManagerConfigDto { workflows: vec![workflow], ..TaskManagerConfigDto::default() },
        }
    }

    fn plan(name: &str, arguments: Value) -> Result<BoardToolPlan, BackendError> {
        board_tool_plan(name, &arguments, &snapshot())
    }

    #[test]
    fn the_board_tools_name_tickets_by_their_title_and_explain_the_rules() {
        assert_eq!(
            plan("set_task_time", json!({"ticketId": "a", "estimatedHours": 6.5, "dedicatedHours": 2})).unwrap().summary,
            "Cambiar el tiempo de «Informe»: estimado 6,5 h, dedicado 2 h."
        );
        assert_eq!(
            plan("move_task_board", json!({"ticketId": "a", "boardId": "home"})).unwrap().summary,
            "Mover «Informe» al tablero «Casa»; sus subtareas van con ella."
        );
        assert_eq!(
            plan("set_task_project", json!({"ticketId": "a", "project": "Remesas"})).unwrap().summary,
            "Poner «Informe» en el proyecto «Remesas» (se crea en el tablero)."
        );
        assert_eq!(
            plan("set_task_dependencies", json!({"ticketId": "b", "dependsOnTicketIds": ["a"]})).unwrap().summary,
            "Hacer que «Revisión» empiece después de «Informe»."
        );
        assert!(plan("set_task_time", json!({"ticketId": "a"})).is_err());
        assert!(plan("start_task_timer", json!({"ticketId": "zzz"})).is_err());
        assert!(plan("toggle_task_subtask", json!({"ticketId": "a", "done": true})).is_err());
        let toggle = plan("toggle_task_subtask", json!({"ticketId": "a1", "done": true})).unwrap();
        assert_eq!(toggle.summary, "Marcar la subtarea «Primer paso» como hecha.");
        let copy = plan("duplicate_task", json!({"ticketId": "a", "title": "Informe Q1"})).unwrap();
        assert_eq!(copy.rename_copy_to.as_deref(), Some("Informe Q1"));
    }

    #[test]
    fn the_workflow_tools_name_the_step_and_the_answer() {
        assert!(plan("move_task_board", json!({"ticketId": "a1", "boardId": "home"})).is_err());
        assert_eq!(
            plan("change_task_state", json!({"ticketId": "a", "state": "Bloqueado"})).unwrap().summary,
            "Cambiar el estado de «Informe» a Bloqueado."
        );
        assert_eq!(
            plan("set_task_workflow", json!({"ticketId": "a", "workflowId": "release"})).unwrap().summary,
            "Iniciar el workflow «Salida» en «Informe»."
        );
        assert!(plan("set_task_workflow", json!({"ticketId": "a", "workflowId": "otro"})).is_err());
        assert_eq!(
            plan("set_task_workflow", json!({"ticketId": "b"})).unwrap().summary,
            "Quitar el workflow de «Revisión» (se pierde el avance del que tenía)."
        );
        assert!(plan("advance_task_workflow", json!({"ticketId": "a"})).is_err());
        assert_eq!(
            plan("advance_task_workflow", json!({"ticketId": "b"})).unwrap().summary,
            "Completar el paso «Validar» del workflow de «Revisión»."
        );
        assert_eq!(
            plan("advance_task_workflow", json!({"ticketId": "b", "stepId": "ok"})).unwrap().summary,
            "Llevar «Revisión» al paso «¿Funciona?» de su workflow (está en «Validar»)."
        );
        let read = workflow_for_agent(&snapshot(), &json!({"ticketId": "b"}), &|ms| jiff::Timestamp::from_millisecond(ms).unwrap().to_zoned(jiff::tz::TimeZone::UTC).datetime()).unwrap();
        assert_eq!(read["workflows"][0]["steps"][1]["options"], json!(["Sí", "No"]));
        assert_eq!(read["ticket"]["currentStep"], "Validar");
        assert_eq!(read["ticket"]["status"], "active");
    }

    #[test]
    fn the_calendar_takes_only_the_fields_sent() {
        let calendar = plan(
            "update_task_board_calendar",
            json!({"boardId": "work", "workdayEnd": "17:00", "workDays": ["lunes", "Mar", "miércoles"], "sprintStartDay": "miercoles", "yearStartMonth": "julio"}),
        )
        .unwrap();
        let TaskBoardIntent::UpdateBoard { plan: Some(saved), name, contexto, .. } = &calendar.intents[0] else {
            panic!("update-board");
        };
        assert_eq!((name.as_str(), contexto.as_str()), ("work", "#Laboral"));
        assert_eq!((saved.day_start_minutes, saved.day_end_minutes), (540, 1020));
        assert_eq!(saved.work_days, [true, true, true, false, false, false, false]);
        assert_eq!((saved.sprint_start_weekday, saved.sprint_weeks, saved.year_start_month), (2, 2, 7));
        assert_eq!(
            calendar.summary,
            "Cambiar el calendario del tablero «work»: jornada 09:00–17:00, días lunes, martes, miércoles, sprints desde el miércoles, año desde julio."
        );
        assert!(plan("update_task_board_calendar", json!({"boardId": "work", "workdayStart": "09:10"})).is_err());
        assert!(plan("update_task_board_calendar", json!({"boardId": "work", "sprintStartDay": "sábado"})).is_err());
        assert!(plan("update_task_board_calendar", json!({"boardId": "work"})).unwrap().intents.is_empty());
    }

    #[test]
    fn the_calendar_fixes_the_day_and_the_number_of_a_sprint() {
        let change = |arguments: Value| calendar_from(&TaskBoardPlanDto::default(), &arguments);
        let (fixed, changes) =
            change(json!({"sprintStartDate": "2026-12-15", "sprintNumber": 6, "sprintRestart": "division"})).unwrap();
        assert_eq!(
            fixed.sprint_anchor,
            Some(SprintAnchorDto { date: "2026-12-15".into(), number: 6, restart: SprintRestart::Division })
        );
        assert_eq!(changes, ["sprint 6 desde el 2026-12-15, numeración que se reinicia cada división"]);
        // Only the date: the number that day already had, restarting each year.
        let anchor = change(json!({"sprintStartDate": "2026-10-14"})).unwrap().0.sprint_anchor.unwrap();
        assert_eq!((anchor.number, anchor.restart), (21, SprintRestart::Year));
        // Another weekday moves the fixed sprint inside its week.
        let moved = calendar_from(&fixed, &json!({"sprintStartDay": "lunes"})).unwrap().0;
        assert_eq!(moved.sprint_anchor.unwrap().date, "2026-12-14");
        let restarted = calendar_from(&fixed, &json!({"sprintRestart": "never"})).unwrap().0.sprint_anchor.unwrap();
        assert_eq!((restarted.number, restarted.restart), (6, SprintRestart::Never));
        let (automatic, changes) = calendar_from(&fixed, &json!({"sprintStartDate": "auto"})).unwrap();
        assert_eq!(automatic.sprint_anchor, None);
        assert_eq!(changes, ["sprints calculados desde el comienzo del año"]);
        for wrong in [
            json!({"sprintNumber": 3}),
            json!({"sprintRestart": "never"}),
            json!({"sprintStartDate": "15/12/2026"}),
            json!({"sprintStartDate": "2026-12-15", "sprintNumber": 0}),
            json!({"sprintStartDate": "2026-12-15", "sprintRestart": "monthly"}),
        ] {
            assert!(change(wrong.clone()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_settings_read_names_the_calendar_projects_and_columns() {
        let settings = board_settings_for_agent(&snapshot(), "work", jiff::civil::date(2026, 10, 19)).unwrap();
        assert_eq!(settings["calendar"]["workday"], "09:00–18:00");
        assert_eq!(settings["calendar"]["currentSprint"], "Sprint 21 · 12 oct – 25 oct");
        assert_eq!(settings["calendar"]["nextDivision"], "Q1 2027 · 1 ene – 31 mar");
        assert!(settings.get("people").is_none());
        assert_eq!(settings["states"][2]["column"], "Bloqueado");
        assert_eq!(settings["states"][0]["tasks"], 2);
    }
}

/// The board `get_task_board_summary` reads: the one named (by id or name),
/// or, with none, the only board or the `default` one.
pub fn summary_board_id(boards: &[crate::task_manager_tools::TaskBoardDto], reference: Option<&str>) -> Result<String, BackendError> {
    let reference = reference.map(str::trim).filter(|reference| !reference.is_empty());
    let found = match reference {
        Some(reference) => boards.iter().find(|board| board.board_id == reference || board.name.eq_ignore_ascii_case(reference)),
        None if boards.len() == 1 => boards.first(),
        None => boards.iter().find(|board| board.board_id == "default"),
    };
    found.map(|board| board.board_id.clone()).ok_or_else(|| {
        let names = boards.iter().map(|board| format!("{} ({})", board.name, board.board_id)).collect::<Vec<_>>().join(", ");
        invalid(format!("Decime qué tablero con boardId: {names}."))
    })
}
