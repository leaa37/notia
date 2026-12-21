//! Card and row actions of the Task Manager and the rules they follow: the
//! column of a task is its state, the running time, undo of
//! finish/cancel/delete, the place of a task among its siblings, moves
//! between boards, duplicates with their subtasks, projects and people of
//! the board, dependencies without cycles and workflows.
//!
//! [`resolve_board_actions`] turns an intent into the mutations the store
//! validates and applies; the interface only sends the intent.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::error::BackendError;
use crate::task_planner::creates_cycle;
use crate::task_board_plan::{fold, next_palette_color, TaskBoardMemberDto, TaskBoardProjectDto, BOARD_PALETTE};
use crate::task_manager_tools::{
    TaskBoardPlanDto, TaskManagerLibrarySnapshotDto, TaskMutationDto, TaskOrderDto, TaskPriority, TaskState,
    TaskTicketDto, TaskUpdateFieldsDto, TaskWorkflowDto, TaskWorkflowStateDto, MAX_TASK_ORDER, MAX_TASK_TAGS,
};
use crate::task_manager_ui::{activity_hours, conflict, invalid, not_found, round_hours, BoardResolver, TaskBoardIntent, ORDER_STEP};

/// How long an undo token stays valid, in milliseconds.
pub const UNDO_WINDOW_MS: i64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoardUndoKind {
    Finish,
    Cancel,
    Delete,
}

/// Mutations that put a finished, cancelled or deleted task back.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardUndoPlan {
    pub kind: BoardUndoKind,
    pub title: String,
    pub mutations: Vec<TaskMutationDto>,
}

/// What an intent produces.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BoardIntentOutcome {
    pub mutations: Vec<TaskMutationDto>,
    pub undo: Option<BoardUndoPlan>,
    /// Ticket the board highlights (created, duplicated or moved).
    pub focus_ticket_id: Option<String>,
}

impl BoardIntentOutcome {
    fn of(mutations: Vec<TaskMutationDto>) -> Self {
        Self { mutations, ..Self::default() }
    }
}

/// Names the board view and the actions need about who is looking.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoardViewer {
    /// Display name of the person looking at the board.
    pub name: Option<String>,
    /// Display name of the library Owner, who owns every board.
    pub owner_name: Option<String>,
    /// Local date, for the sprint and division hints.
    pub today: Option<jiff::civil::Date>,
}

// ---------------------------------------------------------------------------
// Board calendar, people and projects
// ---------------------------------------------------------------------------

/// Workday, sprints and divisions of a board: the saved ones, or the
/// defaults with the board's activity hours.
pub fn board_plan(snapshot: &TaskManagerLibrarySnapshotDto, board_id: &str) -> TaskBoardPlanDto {
    snapshot
        .config
        .boards
        .get(board_id)
        .and_then(|config| config.plan.clone())
        .unwrap_or_else(|| {
            let hours = snapshot
                .boards
                .iter()
                .find(|board| board.board_id == board_id)
                .map(|board| activity_hours(snapshot, board))
                .unwrap_or(24.0);
            TaskBoardPlanDto::from_activity_hours(hours)
        })
}

/// People of a board. A board that never saved them has its owner and the
/// people its tickets are assigned to, colored in palette order.
pub fn board_members(
    snapshot: &TaskManagerLibrarySnapshotDto,
    board_id: &str,
    owner_name: Option<&str>,
) -> Vec<TaskBoardMemberDto> {
    if let Some(members) = snapshot.config.boards.get(board_id).and_then(|config| config.members.clone()) {
        return members;
    }
    let mut members = Vec::<TaskBoardMemberDto>::new();
    if let Some(owner) = owner_name.map(str::trim).filter(|name| !name.is_empty()) {
        members.push(TaskBoardMemberDto { name: owner.to_string(), color: BOARD_PALETTE[0].to_string(), is_owner: true });
    }
    let mut names = snapshot
        .tickets
        .iter()
        .filter(|ticket| ticket.summary.board_id == board_id)
        .flat_map(|ticket| ticket.assignees.iter().cloned())
        .collect::<Vec<_>>();
    names.sort_by_key(|name| fold(name));
    for name in names {
        if !members.iter().any(|member| fold(&member.name) == fold(&name)) {
            let color = BOARD_PALETTE[members.len() % BOARD_PALETTE.len()].to_string();
            members.push(TaskBoardMemberDto { name, color, is_owner: false });
        }
    }
    members
}

/// Projects of a board. A board that never saved them has the projects of
/// its tickets.
pub fn board_projects(snapshot: &TaskManagerLibrarySnapshotDto, board_id: &str) -> Vec<TaskBoardProjectDto> {
    if let Some(projects) = snapshot.config.boards.get(board_id).and_then(|config| config.projects.clone()) {
        return projects;
    }
    let mut names = snapshot
        .tickets
        .iter()
        .filter(|ticket| ticket.summary.board_id == board_id)
        .filter_map(|ticket| ticket.project.clone())
        .collect::<Vec<_>>();
    names.sort_by_key(|name| fold(name));
    let mut projects = Vec::<TaskBoardProjectDto>::new();
    for name in names {
        if !projects.iter().any(|project| fold(&project.name) == fold(&name)) {
            let color = next_palette_color(projects.iter().map(|project| project.color.as_str()));
            projects.push(TaskBoardProjectDto { name, color });
        }
    }
    projects
}

/// Color the next person of a board gets: the palette in rotation.
pub fn next_member_color(members: &[TaskBoardMemberDto]) -> String {
    BOARD_PALETTE[members.len() % BOARD_PALETTE.len()].to_string()
}

/// Color the next project gets: the first one no project uses.
pub fn next_project_color(projects: &[TaskBoardProjectDto]) -> String {
    next_palette_color(projects.iter().map(|project| project.color.as_str()))
}

/// Initials a person shows on an avatar: the first letter of the first two
/// words, or the first two letters of a single word.
pub fn initials(name: &str) -> String {
    let words = name.split_whitespace().collect::<Vec<_>>();
    let letters = match words.as_slice() {
        [] => String::new(),
        [single] => single.chars().take(2).collect(),
        [first, second, ..] => first.chars().take(1).chain(second.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

/// What the planner needs about one board: its open root tasks in the order
/// of the Table, its calendar and its people, at the device's local `now`.
pub fn planner_input(
    snapshot: &TaskManagerLibrarySnapshotDto,
    board_name: &str,
    now: jiff::civil::DateTime,
    now_ms: i64,
    viewer: &BoardViewer,
) -> Result<crate::task_planner::PlannerInput, BackendError> {
    let board = snapshot
        .boards
        .iter()
        .find(|board| board.name == board_name || fold(&board.name) == fold(board_name))
        .ok_or_else(|| not_found(format!("El tablero «{board_name}» no existe.")))?;
    let tasks = siblings(snapshot, &board.board_id, None, "")
        .into_iter()
        .filter(|ticket| !ticket.summary.state.is_archived())
        .map(|ticket| crate::task_planner::PlannerTask {
            id: ticket.summary.ticket_id.clone(),
            task_path: ticket.summary.logical_path.clone(),
            title: ticket.summary.title.clone(),
            state: ticket.summary.state,
            priority: ticket.summary.priority,
            estimate_hours: (ticket.estimated_hours > 0.0).then_some(ticket.estimated_hours),
            spent_hours: live_dedicated_hours(ticket, now_ms),
            people: ticket.assignees.clone(),
            depends_on: ticket.dependencies.clone(),
        })
        .collect();
    Ok(crate::task_planner::PlannerInput {
        tasks,
        plan: board_plan(snapshot, &board.board_id),
        now,
        members: board_members(snapshot, &board.board_id, viewer.owner_name.as_deref()),
        viewer: viewer.name.clone(),
    })
}

// ---------------------------------------------------------------------------
// Running time
// ---------------------------------------------------------------------------

/// Dedicated hours of a ticket, counting the time it has been running.
pub fn live_dedicated_hours(ticket: &TaskTicketDto, now_ms: i64) -> f64 {
    match (ticket.summary.state, ticket.started_at_unix_ms) {
        (TaskState::InProgress, Some(started)) => {
            round_hours(ticket.dedicated_hours + (now_ms - started).max(0) as f64 / 3_600_000.0)
        }
        _ => ticket.dedicated_hours,
    }
}

/// Fields that take a ticket to `state` at `now_ms`: starting sets the
/// running time; any other state adds it to the dedicated hours. Finishing
/// and cancelling stamp the closing date; reopening clears it.
pub fn state_change_fields(ticket: &TaskTicketDto, state: TaskState, now_ms: i64) -> TaskUpdateFieldsDto {
    let mut fields = TaskUpdateFieldsDto { state: Some(state), ..TaskUpdateFieldsDto::default() };
    let running = ticket.summary.state == TaskState::InProgress && ticket.started_at_unix_ms.is_some();
    if state == TaskState::InProgress {
        if !running {
            fields.started_at_unix_ms = Some(Some(now_ms));
        }
    } else {
        if running {
            fields.dedicated_hours = Some(live_dedicated_hours(ticket, now_ms));
        }
        if ticket.started_at_unix_ms.is_some() {
            fields.started_at_unix_ms = Some(None);
        }
    }
    if matches!(state, TaskState::Completed | TaskState::Cancelled) {
        fields.closed_at_unix_ms = Some(Some(now_ms));
    } else if ticket.closed_at_unix_ms.is_some() {
        fields.closed_at_unix_ms = Some(None);
    }
    fields
}

/// Fields that put a ticket back as it was before a finish or a cancel.
fn restore_fields(ticket: &TaskTicketDto) -> TaskUpdateFieldsDto {
    TaskUpdateFieldsDto {
        state: Some(ticket.summary.state),
        dedicated_hours: Some(ticket.dedicated_hours),
        started_at_unix_ms: Some(ticket.started_at_unix_ms),
        closed_at_unix_ms: Some(ticket.closed_at_unix_ms),
        ..TaskUpdateFieldsDto::default()
    }
}

fn update(ticket_id: &str, fields: TaskUpdateFieldsDto) -> TaskMutationDto {
    TaskMutationDto::UpdateTicket { ticket_id: ticket_id.to_string(), fields }
}

// ---------------------------------------------------------------------------
// Actions
// ---------------------------------------------------------------------------

/// Order of tickets nobody arranged; they go after the arranged ones.
pub(crate) const UNARRANGED_ORDER: f64 = 999_999.0;

/// Tickets of a board with the same parent (none: its tasks), as they are
/// listed: by order, then by title.
pub(crate) fn siblings<'a>(
    snapshot: &'a TaskManagerLibrarySnapshotDto,
    board_id: &str,
    parent_id: Option<&str>,
    except: &str,
) -> Vec<&'a TaskTicketDto> {
    let mut siblings = snapshot
        .tickets
        .iter()
        .filter(|ticket| {
            ticket.summary.board_id == board_id
                && ticket.summary.parent_ticket_id.as_deref() == parent_id
                && ticket.summary.ticket_id != except
        })
        .collect::<Vec<_>>();
    siblings.sort_by(listed_order);
    siblings
}

/// How tickets of a list are compared: by order, then by title.
pub(crate) fn listed_order(left: &&TaskTicketDto, right: &&TaskTicketDto) -> std::cmp::Ordering {
    left.order
        .total_cmp(&right.order)
        .then_with(|| left.summary.title.cmp(&right.summary.title))
        .then_with(|| left.summary.ticket_id.cmp(&right.summary.ticket_id))
}

/// Order after the last sibling.
pub(crate) fn bottom_order(siblings: &[&TaskTicketDto]) -> f64 {
    match siblings.last() {
        None => ORDER_STEP,
        Some(last) if last.order >= UNARRANGED_ORDER => UNARRANGED_ORDER,
        Some(last) => last.order + ORDER_STEP,
    }
}

/// Order that puts a ticket at `index` of its siblings (already without
/// it). When there is no room between its neighbours the whole list is
/// numbered again: the new orders of the siblings come along.
pub(crate) fn order_at(siblings: &[&TaskTicketDto], index: usize) -> (f64, Vec<TaskOrderDto>) {
    let index = index.min(siblings.len());
    let previous = index.checked_sub(1).map(|index| siblings[index].order);
    let next = siblings.get(index).map(|ticket| ticket.order);
    let single = match (previous, next) {
        (None, None) => Some(ORDER_STEP),
        // Before the first: a step below it, or halfway to 0 when a step
        // would go below 0 (orders are never negative).
        (None, Some(next)) => {
            let order = if next >= 2.0 * ORDER_STEP { next - ORDER_STEP } else { next / 2.0 };
            (order < next && order > 0.001).then_some(order)
        }
        (Some(previous), None) => Some(previous + ORDER_STEP),
        (Some(previous), Some(next)) => {
            let middle = (previous + next) / 2.0;
            (middle > previous && middle < next).then_some(middle)
        }
    }
    .filter(|order| (0.0..=MAX_TASK_ORDER).contains(order));
    match single {
        Some(order) => (order, Vec::new()),
        None => {
            let place = |position: usize| (position as f64 + 1.0) * ORDER_STEP;
            let orders = siblings
                .iter()
                .enumerate()
                .map(|(position, ticket)| (ticket, place(if position < index { position } else { position + 1 })))
                .filter(|(ticket, order)| ticket.order != *order)
                .map(|(ticket, order)| TaskOrderDto { ticket_id: ticket.summary.ticket_id.clone(), order })
                .collect();
            (place(index), orders)
        }
    }
}

/// The renumbering a placement needs, as one mutation.
fn arrange(orders: Vec<TaskOrderDto>) -> Option<TaskMutationDto> {
    (!orders.is_empty()).then_some(TaskMutationDto::ArrangeTickets { orders })
}

/// Puts a ticket first among its siblings with the other `fields`.
fn to_the_top(snapshot: &TaskManagerLibrarySnapshotDto, ticket: &TaskTicketDto, mut fields: TaskUpdateFieldsDto) -> Vec<TaskMutationDto> {
    let siblings = siblings(snapshot, &ticket.summary.board_id, ticket.summary.parent_ticket_id.as_deref(), &ticket.summary.ticket_id);
    let is_first = siblings.first().is_none_or(|first| listed_order(&ticket, first).is_lt());
    let mut mutations = Vec::new();
    if !is_first {
        let (order, moved) = order_at(&siblings, 0);
        fields.order = Some(order);
        mutations.extend(arrange(moved));
    }
    if !fields.is_empty() {
        mutations.push(update(&ticket.summary.ticket_id, fields));
    }
    mutations
}

/// Fields of a task that ends: like any change of state, and a task without
/// dedicated hours takes its estimate as the time it took.
fn finish_fields(ticket: &TaskTicketDto, now_ms: i64) -> TaskUpdateFieldsDto {
    let mut fields = state_change_fields(ticket, TaskState::Completed, now_ms);
    if live_dedicated_hours(ticket, now_ms) <= 0.0 && ticket.estimated_hours > 0.0 {
        fields.dedicated_hours = Some(ticket.estimated_hours);
    }
    fields
}

fn workflow_named<'a>(snapshot: &'a TaskManagerLibrarySnapshotDto, id: &str) -> Result<&'a TaskWorkflowDto, BackendError> {
    let id = id.trim();
    snapshot
        .config
        .workflows
        .iter()
        .find(|workflow| workflow.id == id)
        .or_else(|| snapshot.config.workflows.iter().find(|workflow| fold(&workflow.name) == fold(id)))
        .ok_or_else(|| not_found("Ese workflow no existe."))
}

/// Workflow state of a ticket with its template.
fn workflow_of<'a>(
    snapshot: &'a TaskManagerLibrarySnapshotDto,
    ticket: &'a TaskTicketDto,
) -> Result<(&'a TaskWorkflowDto, &'a TaskWorkflowStateDto), BackendError> {
    let state = ticket.workflow.as_ref().ok_or_else(|| invalid("La tarea no tiene workflow."))?;
    let workflow = snapshot
        .config
        .workflows
        .iter()
        .find(|workflow| workflow.id == state.workflow_id)
        .ok_or_else(|| not_found("El workflow de esta tarea ya no existe. Podés quitarlo o elegir otro."))?;
    Ok((workflow, state))
}

/// Mutations that put a finished or cancelled task where `place` left it.
fn with_undo(ticket: &TaskTicketDto, state: Option<TaskState>, mutations: Vec<TaskMutationDto>) -> BoardIntentOutcome {
    let kind = match state {
        Some(TaskState::Completed) => Some(BoardUndoKind::Finish),
        Some(TaskState::Cancelled) => Some(BoardUndoKind::Cancel),
        _ => None,
    };
    BoardIntentOutcome {
        mutations,
        undo: kind.map(|kind| BoardUndoPlan {
            kind,
            title: ticket.summary.title.clone(),
            mutations: vec![update(&ticket.summary.ticket_id, restore_fields(ticket))],
        }),
        focus_ticket_id: Some(ticket.summary.ticket_id.clone()),
    }
}

fn clean_title(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn depends_on_map(snapshot: &TaskManagerLibrarySnapshotDto) -> HashMap<String, Vec<String>> {
    let ids = snapshot.tickets.iter().map(|ticket| ticket.summary.ticket_id.as_str()).collect::<HashSet<_>>();
    snapshot
        .tickets
        .iter()
        .map(|ticket| {
            let dependencies = ticket.dependencies.iter().filter(|id| ids.contains(id.as_str())).cloned().collect();
            (ticket.summary.ticket_id.clone(), dependencies)
        })
        .collect()
}

fn member_named<'a>(members: &'a [TaskBoardMemberDto], name: &str) -> Option<&'a TaskBoardMemberDto> {
    members.iter().find(|member| fold(&member.name) == fold(name))
}

/// Resolves the card and board actions; `None` when the intent is not one
/// of them.
pub(crate) fn resolve_board_actions(
    resolver: &BoardResolver<'_>,
    intent: &TaskBoardIntent,
    new_id: &mut dyn FnMut() -> String,
    now_ms: i64,
    viewer: &BoardViewer,
) -> Option<Result<BoardIntentOutcome, BackendError>> {
    let is_action = matches!(
        intent,
        TaskBoardIntent::ChangeState { .. }
            | TaskBoardIntent::StartTask { .. }
            | TaskBoardIntent::PauseTask { .. }
            | TaskBoardIntent::UnblockTask { .. }
            | TaskBoardIntent::FinishTask { .. }
            | TaskBoardIntent::CancelTask { .. }
            | TaskBoardIntent::DeleteTask { .. }
            | TaskBoardIntent::RenameTask { .. }
            | TaskBoardIntent::MarkUrgent { .. }
            | TaskBoardIntent::PlaceTask { .. }
            | TaskBoardIntent::MoveTaskToBoard { .. }
            | TaskBoardIntent::DuplicateTask { .. }
            | TaskBoardIntent::SetTaskProject { .. }
            | TaskBoardIntent::SetTaskPeople { .. }
            | TaskBoardIntent::SetTaskTime { .. }
            | TaskBoardIntent::SetBlockNote { .. }
            | TaskBoardIntent::AddSubtask { .. }
            | TaskBoardIntent::ToggleSubtask { .. }
            | TaskBoardIntent::SetDependencies { .. }
            | TaskBoardIntent::RestoreTasks { .. }
            | TaskBoardIntent::DeleteTasks { .. }
            | TaskBoardIntent::AddBoardMember { .. }
            | TaskBoardIntent::RemoveBoardMember { .. }
            | TaskBoardIntent::AddBoardProject { .. }
            | TaskBoardIntent::RemoveBoardProject { .. }
            | TaskBoardIntent::MoveBoard { .. }
            | TaskBoardIntent::ReorderBoards { .. }
            | TaskBoardIntent::SetTaskWorkflow { .. }
            | TaskBoardIntent::AdvanceWorkflow { .. }
            | TaskBoardIntent::GoToWorkflowStep { .. }
            | TaskBoardIntent::SaveWorkflow { .. }
            | TaskBoardIntent::DeleteWorkflow { .. }
    );
    if !is_action {
        return None;
    }
    let snapshot = resolver.library();
    let ticket_of = |path: &str| resolver.ticket(path);
    let outcome = (|| -> Result<BoardIntentOutcome, BackendError> {
        Ok(match intent {
            TaskBoardIntent::ChangeState { task_path, state } => {
                let ticket = ticket_of(task_path)?;
                transition(ticket, *state, now_ms)
            }
            TaskBoardIntent::StartTask { task_path } => {
                let ticket = ticket_of(task_path)?;
                if ticket.summary.state == TaskState::InProgress {
                    return Ok(BoardIntentOutcome::default());
                }
                BoardIntentOutcome {
                    mutations: to_the_top(snapshot, ticket, state_change_fields(ticket, TaskState::InProgress, now_ms)),
                    undo: None,
                    focus_ticket_id: Some(ticket.summary.ticket_id.clone()),
                }
            }
            TaskBoardIntent::MarkUrgent { task_path } => {
                let ticket = ticket_of(task_path)?;
                // A blocked task is urgent but it still cannot go on.
                let mut fields = match ticket.summary.state {
                    TaskState::InProgress | TaskState::Blocked => TaskUpdateFieldsDto::default(),
                    _ => state_change_fields(ticket, TaskState::InProgress, now_ms),
                };
                if ticket.summary.priority < TaskPriority::Urgent {
                    fields.priority = Some(TaskPriority::Urgent);
                }
                BoardIntentOutcome {
                    mutations: to_the_top(snapshot, ticket, fields),
                    undo: None,
                    focus_ticket_id: Some(ticket.summary.ticket_id.clone()),
                }
            }
            TaskBoardIntent::PlaceTask { task_path, ordered_paths, state } => {
                let ticket = ticket_of(task_path)?;
                let state = state.filter(|state| *state != ticket.summary.state);
                let mut fields = match state {
                    Some(TaskState::Completed) => finish_fields(ticket, now_ms),
                    Some(state) => state_change_fields(ticket, state, now_ms),
                    None => TaskUpdateFieldsDto::default(),
                };
                let mut mutations = Vec::new();
                // Finished and cancelled tasks are listed by date: they have
                // no place of their own.
                if !state.unwrap_or(ticket.summary.state).is_archived() {
                    let parent_id = ticket.summary.parent_ticket_id.as_deref();
                    let siblings = siblings(snapshot, &ticket.summary.board_id, parent_id, &ticket.summary.ticket_id);
                    let place = place_among(resolver, ticket, ordered_paths, &siblings)?;
                    if siblings.iter().filter(|sibling| listed_order(sibling, &&*ticket).is_lt()).count() != place {
                        let (order, moved) = order_at(&siblings, place);
                        fields.order = Some(order);
                        mutations.extend(arrange(moved));
                    }
                }
                if !fields.is_empty() {
                    mutations.push(update(&ticket.summary.ticket_id, fields));
                }
                with_undo(ticket, state, mutations)
            }
            TaskBoardIntent::PauseTask { task_path } | TaskBoardIntent::UnblockTask { task_path } => {
                transition(ticket_of(task_path)?, TaskState::Pending, now_ms)
            }
            TaskBoardIntent::FinishTask { task_path } => transition(ticket_of(task_path)?, TaskState::Completed, now_ms),
            TaskBoardIntent::CancelTask { task_path } => transition(ticket_of(task_path)?, TaskState::Cancelled, now_ms),
            TaskBoardIntent::DeleteTask { task_path } => {
                let ticket = ticket_of(task_path)?;
                let comments = snapshot
                    .comments
                    .iter()
                    .filter(|comment| comment.ticket_id == ticket.summary.ticket_id)
                    .cloned()
                    .collect();
                BoardIntentOutcome {
                    mutations: vec![TaskMutationDto::DeleteTicket { ticket_id: ticket.summary.ticket_id.clone() }],
                    undo: Some(BoardUndoPlan {
                        kind: BoardUndoKind::Delete,
                        title: ticket.summary.title.clone(),
                        mutations: vec![TaskMutationDto::RestoreDeletedTicket {
                            ticket: Box::new(ticket.clone()),
                            comments,
                        }],
                    }),
                    focus_ticket_id: None,
                }
            }
            TaskBoardIntent::RenameTask { task_path, title } => {
                let ticket = ticket_of(task_path)?;
                let title = clean_title(title);
                if title.is_empty() || title == ticket.summary.title {
                    return Ok(BoardIntentOutcome::default());
                }
                BoardIntentOutcome {
                    mutations: vec![update(
                        &ticket.summary.ticket_id,
                        TaskUpdateFieldsDto { title: Some(title), ..TaskUpdateFieldsDto::default() },
                    )],
                    undo: None,
                    focus_ticket_id: Some(ticket.summary.ticket_id.clone()),
                }
            }
            TaskBoardIntent::MoveTaskToBoard { task_path, board } => {
                let ticket = ticket_of(task_path)?;
                if ticket.summary.parent_ticket_id.is_some() {
                    return Err(invalid("Las subtareas cambian de tablero con su tarea."));
                }
                let target = resolver.board(board)?;
                if target.board_id == ticket.summary.board_id {
                    return Ok(BoardIntentOutcome::default());
                }
                let mut mutations = Vec::new();
                mutations.extend(people_for_board(snapshot, ticket, &target.board_id, viewer));
                mutations.push(TaskMutationDto::MoveTicket {
                    ticket_id: ticket.summary.ticket_id.clone(),
                    board_id: target.board_id.clone(),
                    order: Some(bottom_order(&siblings(snapshot, &target.board_id, None, ""))),
                });
                BoardIntentOutcome { mutations, undo: None, focus_ticket_id: Some(ticket.summary.ticket_id.clone()) }
            }
            TaskBoardIntent::DuplicateTask { task_path } => duplicate(resolver, ticket_of(task_path)?, new_id)?,
            TaskBoardIntent::SetTaskProject { task_path, project } => {
                let ticket = ticket_of(task_path)?;
                let requested = clean_title(project);
                let mut mutations = Vec::new();
                let name = if requested.is_empty() {
                    String::new()
                } else {
                    let mut projects = board_projects(snapshot, &ticket.summary.board_id);
                    match projects.iter().find(|candidate| fold(&candidate.name) == fold(&requested)) {
                        Some(existing) => existing.name.clone(),
                        None => {
                            let color = next_project_color(&projects);
                            projects.push(TaskBoardProjectDto { name: requested.clone(), color });
                            mutations.push(people_update(&ticket.summary.board_id, None, Some(projects), Vec::new(), Vec::new()));
                            requested
                        }
                    }
                };
                if ticket.project.clone().unwrap_or_default() != name {
                    mutations.push(update(
                        &ticket.summary.ticket_id,
                        TaskUpdateFieldsDto { project: Some(name), ..TaskUpdateFieldsDto::default() },
                    ));
                }
                BoardIntentOutcome { mutations, undo: None, focus_ticket_id: Some(ticket.summary.ticket_id.clone()) }
            }
            TaskBoardIntent::SetTaskPeople { task_path, people } => {
                let ticket = ticket_of(task_path)?;
                let members = board_members(snapshot, &ticket.summary.board_id, viewer.owner_name.as_deref());
                let mut names = Vec::new();
                for name in people.iter().map(|name| name.trim()).filter(|name| !name.is_empty()) {
                    let member = member_named(&members, name)
                        .ok_or_else(|| invalid(format!("«{name}» no está en el tablero. Agregala desde Personas y proyectos.")))?;
                    if !names.contains(&member.name) {
                        names.push(member.name.clone());
                    }
                }
                BoardIntentOutcome::of(vec![update(
                    &ticket.summary.ticket_id,
                    TaskUpdateFieldsDto { assignees: Some(names), ..TaskUpdateFieldsDto::default() },
                )])
            }
            TaskBoardIntent::SetTaskTime { task_path, estimated_hours, dedicated_hours } => {
                let ticket = ticket_of(task_path)?;
                let hours = |value: f64, field: &str| -> Result<f64, BackendError> {
                    if value.is_finite() {
                        Ok(round_hours(value.max(0.0)))
                    } else {
                        Err(invalid(format!("Las horas {field} no son válidas.")))
                    }
                };
                let mut fields = TaskUpdateFieldsDto::default();
                if let Some(value) = estimated_hours {
                    fields.estimated_hours = Some(hours(*value, "estimadas")?);
                }
                if let Some(value) = dedicated_hours {
                    fields.dedicated_hours = Some(hours(*value, "dedicadas")?);
                    // A running task keeps running from the new total.
                    if ticket.summary.state == TaskState::InProgress && ticket.started_at_unix_ms.is_some() {
                        fields.started_at_unix_ms = Some(Some(now_ms));
                    }
                }
                if fields.is_empty() {
                    return Ok(BoardIntentOutcome::default());
                }
                BoardIntentOutcome::of(vec![update(&ticket.summary.ticket_id, fields)])
            }
            TaskBoardIntent::SetBlockNote { task_path, note } => {
                let ticket = ticket_of(task_path)?;
                BoardIntentOutcome::of(vec![update(
                    &ticket.summary.ticket_id,
                    TaskUpdateFieldsDto { block_note: Some(note.trim().to_string()), ..TaskUpdateFieldsDto::default() },
                )])
            }
            TaskBoardIntent::AddSubtask { task_path, title } => {
                let ticket = ticket_of(task_path)?;
                if ticket.summary.parent_ticket_id.is_some() {
                    return Err(invalid("Las subtareas no tienen subtareas propias."));
                }
                let title = clean_title(title);
                if title.is_empty() {
                    return Ok(BoardIntentOutcome::default());
                }
                let parent_id = ticket.summary.ticket_id.as_str();
                BoardIntentOutcome::of(vec![TaskMutationDto::AddSubtask {
                    parent_ticket_id: parent_id.to_string(),
                    ticket_id: new_id(),
                    title,
                    content: String::new(),
                    priority: TaskPriority::Medium,
                    order: Some(bottom_order(&siblings(snapshot, &ticket.summary.board_id, Some(parent_id), ""))),
                }])
            }
            TaskBoardIntent::ToggleSubtask { task_path } => {
                let ticket = ticket_of(task_path)?;
                let state = if ticket.summary.state == TaskState::Completed { TaskState::Pending } else { TaskState::Completed };
                BoardIntentOutcome::of(vec![update(&ticket.summary.ticket_id, state_change_fields(ticket, state, now_ms))])
            }
            TaskBoardIntent::SetDependencies { task_path, dependency_paths } => {
                let ticket = ticket_of(task_path)?;
                let mut ids = Vec::new();
                for path in dependency_paths {
                    let dependency = ticket_of(path)?;
                    if dependency.summary.board_id != ticket.summary.board_id {
                        return Err(invalid("Una tarea solo depende de tareas de su tablero."));
                    }
                    if !ids.contains(&dependency.summary.ticket_id) {
                        ids.push(dependency.summary.ticket_id.clone());
                    }
                }
                if ids.len() > MAX_TASK_TAGS {
                    return Err(invalid("Una tarea depende de 20 tareas como máximo."));
                }
                let mut depends_on = depends_on_map(snapshot);
                depends_on.insert(ticket.summary.ticket_id.clone(), Vec::new());
                if let Some(cycle) = ids.iter().find(|id| creates_cycle(&depends_on, &ticket.summary.ticket_id, id)) {
                    let title = snapshot
                        .tickets
                        .iter()
                        .find(|candidate| &candidate.summary.ticket_id == cycle)
                        .map(|candidate| candidate.summary.title.clone())
                        .unwrap_or_default();
                    return Err(invalid(format!("Crearía un ciclo: «{title}» ya espera a esta tarea.")));
                }
                BoardIntentOutcome::of(vec![update(
                    &ticket.summary.ticket_id,
                    TaskUpdateFieldsDto { dependencies: Some(ids), ..TaskUpdateFieldsDto::default() },
                )])
            }
            TaskBoardIntent::RestoreTasks { task_paths } => {
                let mut mutations = Vec::new();
                for path in task_paths {
                    let ticket = ticket_of(path)?;
                    mutations.push(update(&ticket.summary.ticket_id, state_change_fields(ticket, TaskState::Pending, now_ms)));
                }
                BoardIntentOutcome::of(mutations)
            }
            TaskBoardIntent::DeleteTasks { task_paths } => {
                let mut mutations = Vec::new();
                let mut deleted = HashSet::new();
                for path in task_paths {
                    let ticket = ticket_of(path)?;
                    // Subtasks go first: a ticket with subtasks cannot be deleted.
                    for child in snapshot
                        .tickets
                        .iter()
                        .filter(|child| child.summary.parent_ticket_id.as_deref() == Some(ticket.summary.ticket_id.as_str()))
                    {
                        if deleted.insert(child.summary.ticket_id.clone()) {
                            mutations.push(TaskMutationDto::DeleteTicket { ticket_id: child.summary.ticket_id.clone() });
                        }
                    }
                    if deleted.insert(ticket.summary.ticket_id.clone()) {
                        mutations.push(TaskMutationDto::DeleteTicket { ticket_id: ticket.summary.ticket_id.clone() });
                    }
                }
                BoardIntentOutcome::of(mutations)
            }
            TaskBoardIntent::AddBoardMember { board, name } => {
                let board = resolver.board(board)?;
                let name = clean_title(name);
                if name.is_empty() {
                    return Err(invalid("Escribí el nombre de la persona."));
                }
                let mut members = board_members(snapshot, &board.board_id, viewer.owner_name.as_deref());
                if member_named(&members, &name).is_some() {
                    return Err(conflict("Esa persona ya está en el tablero."));
                }
                let color = next_member_color(&members);
                members.push(TaskBoardMemberDto { name, color, is_owner: false });
                BoardIntentOutcome::of(vec![people_update(&board.board_id, Some(members), None, Vec::new(), Vec::new())])
            }
            TaskBoardIntent::RemoveBoardMember { board, name } => {
                let board = resolver.board(board)?;
                let mut members = board_members(snapshot, &board.board_id, viewer.owner_name.as_deref());
                let member = member_named(&members, name).cloned().ok_or_else(|| invalid("Esa persona no está en el tablero."))?;
                if member.is_owner {
                    return Err(invalid("El propietario no se puede quitar del tablero."));
                }
                members.retain(|candidate| fold(&candidate.name) != fold(&member.name));
                BoardIntentOutcome::of(vec![people_update(&board.board_id, Some(members), None, vec![member.name], Vec::new())])
            }
            TaskBoardIntent::AddBoardProject { board, name, color } => {
                let board = resolver.board(board)?;
                let name = clean_title(name);
                if name.is_empty() {
                    return Err(invalid("Escribí el nombre del proyecto."));
                }
                let mut projects = board_projects(snapshot, &board.board_id);
                if projects.iter().any(|project| fold(&project.name) == fold(&name)) {
                    return Err(conflict("Ya existe un proyecto con ese nombre."));
                }
                let color = if crate::task_board_plan::is_hex_color(color.trim()) {
                    color.trim().to_ascii_uppercase()
                } else {
                    next_project_color(&projects)
                };
                projects.push(TaskBoardProjectDto { name, color });
                BoardIntentOutcome::of(vec![people_update(&board.board_id, None, Some(projects), Vec::new(), Vec::new())])
            }
            TaskBoardIntent::RemoveBoardProject { board, name } => {
                let board = resolver.board(board)?;
                let mut projects = board_projects(snapshot, &board.board_id);
                let project = projects
                    .iter()
                    .find(|project| fold(&project.name) == fold(name))
                    .cloned()
                    .ok_or_else(|| invalid("Ese proyecto no está en el tablero."))?;
                projects.retain(|candidate| fold(&candidate.name) != fold(&project.name));
                BoardIntentOutcome::of(vec![people_update(&board.board_id, None, Some(projects), Vec::new(), vec![project.name])])
            }
            TaskBoardIntent::MoveBoard { name, direction } => {
                let board = resolver.board(name)?;
                let mut order = board_order(snapshot);
                let index = order.iter().position(|id| *id == board.board_id).unwrap_or(0);
                let target = match direction.as_str() {
                    "up" if index > 0 => index - 1,
                    "down" if index + 1 < order.len() => index + 1,
                    _ => return Ok(BoardIntentOutcome::default()),
                };
                order.swap(index, target);
                BoardIntentOutcome::of(vec![TaskMutationDto::ReorderBoards { board_ids: order }])
            }
            TaskBoardIntent::ReorderBoards { names } => {
                let current = board_order(snapshot);
                let mut order = Vec::new();
                for name in names {
                    let id = &resolver.board(name)?.board_id;
                    if !order.contains(id) {
                        order.push(id.clone());
                    }
                }
                // Boards the view did not name go after the named ones: the
                // store only accepts a complete order.
                order.extend(current.iter().filter(|id| !order.contains(id)).cloned().collect::<Vec<_>>());
                if order == current {
                    return Ok(BoardIntentOutcome::default());
                }
                BoardIntentOutcome::of(vec![TaskMutationDto::ReorderBoards { board_ids: order }])
            }
            TaskBoardIntent::SetTaskWorkflow { task_path, workflow_id } => {
                let ticket = ticket_of(task_path)?;
                let next = match workflow_id.trim() {
                    "" => None,
                    id => Some(TaskWorkflowStateDto::start(workflow_named(snapshot, id)?)),
                };
                if next == ticket.workflow {
                    return Ok(BoardIntentOutcome::default());
                }
                BoardIntentOutcome::of(vec![set_workflow(ticket, next)])
            }
            TaskBoardIntent::AdvanceWorkflow { task_path, branch } => {
                let ticket = ticket_of(task_path)?;
                let (workflow, state) = workflow_of(snapshot, ticket)?;
                let next = crate::task_workflow::advance(workflow, state, branch.as_deref(), now_ms)?;
                BoardIntentOutcome::of(vec![set_workflow(ticket, Some(next))])
            }
            TaskBoardIntent::GoToWorkflowStep { task_path, step_id } => {
                let ticket = ticket_of(task_path)?;
                let (workflow, state) = workflow_of(snapshot, ticket)?;
                match crate::task_workflow::go_to(workflow, state, step_id, now_ms)? {
                    Some(next) => BoardIntentOutcome::of(vec![set_workflow(ticket, Some(next))]),
                    None => BoardIntentOutcome::default(),
                }
            }
            TaskBoardIntent::SaveWorkflow { workflow } => {
                let workflow = workflow.normalized(snapshot.config.workflows.iter().map(|known| known.id.as_str()));
                BoardIntentOutcome::of(vec![TaskMutationDto::SaveWorkflow { workflow }])
            }
            TaskBoardIntent::DeleteWorkflow { workflow_id } => BoardIntentOutcome::of(vec![TaskMutationDto::DeleteWorkflow {
                workflow_id: workflow_named(snapshot, workflow_id)?.id.clone(),
            }]),
            _ => BoardIntentOutcome::default(),
        })
    })();
    Some(outcome)
}

fn set_workflow(ticket: &TaskTicketDto, state: Option<TaskWorkflowStateDto>) -> TaskMutationDto {
    update(&ticket.summary.ticket_id, TaskUpdateFieldsDto { workflow: Some(state), ..TaskUpdateFieldsDto::default() })
}

fn board_order(snapshot: &TaskManagerLibrarySnapshotDto) -> Vec<String> {
    let mut boards = snapshot.boards.iter().collect::<Vec<_>>();
    boards.sort_by(|left, right| left.shown_order(right));
    boards.into_iter().map(|board| board.board_id.clone()).collect()
}

/// Place of a dropped ticket among its siblings: after the one shown before
/// it, or before the one shown after it.
fn place_among(
    resolver: &BoardResolver<'_>,
    ticket: &TaskTicketDto,
    ordered_paths: &[String],
    siblings: &[&TaskTicketDto],
) -> Result<usize, BackendError> {
    if ordered_paths.len() > crate::task_manager_tools::MAX_TASK_TICKETS {
        return Err(invalid("La reorganización supera el límite de tareas."));
    }
    let shown = ordered_paths
        .iter()
        .map(|path| resolver.ticket(path).map(|ticket| ticket.summary.ticket_id.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    let index = shown
        .iter()
        .position(|id| *id == ticket.summary.ticket_id)
        .ok_or_else(|| invalid("La tarea movida no está en la lista de destino."))?;
    let place = |id: &str| siblings.iter().position(|sibling| sibling.summary.ticket_id == id);
    let foreign = shown.iter().any(|id| *id != ticket.summary.ticket_id && place(id).is_none());
    if foreign {
        return Err(invalid("Las tareas solo se ordenan dentro de su tablero o de su tarea."));
    }
    Ok(match (index.checked_sub(1), shown.get(index + 1)) {
        (Some(previous), _) => place(shown[previous]).map_or(siblings.len(), |place| place + 1),
        (None, Some(next)) => place(next).unwrap_or(0),
        (None, None) => siblings.iter().filter(|sibling| listed_order(sibling, &&*ticket).is_lt()).count(),
    })
}

/// People and projects a task and its subtasks need in the board they go
/// to, when that board keeps its own list.
fn people_for_board(
    snapshot: &TaskManagerLibrarySnapshotDto,
    ticket: &TaskTicketDto,
    board_id: &str,
    viewer: &BoardViewer,
) -> Option<TaskMutationDto> {
    let id = ticket.summary.ticket_id.as_str();
    let moved = snapshot
        .tickets
        .iter()
        .filter(|candidate| candidate.summary.ticket_id == id || candidate.summary.parent_ticket_id.as_deref() == Some(id))
        .collect::<Vec<_>>();
    let config = snapshot.config.boards.get(board_id)?;
    let mut members = board_members(snapshot, board_id, viewer.owner_name.as_deref());
    let mut projects = board_projects(snapshot, board_id);
    let (known_members, known_projects) = (members.len(), projects.len());
    if config.members.is_some() {
        for name in moved.iter().flat_map(|ticket| ticket.assignees.iter()) {
            if member_named(&members, name).is_none() {
                let color = next_member_color(&members);
                members.push(TaskBoardMemberDto { name: name.clone(), color, is_owner: false });
            }
        }
    }
    if config.projects.is_some() {
        let source = board_projects(snapshot, &ticket.summary.board_id);
        for name in moved.iter().filter_map(|ticket| ticket.project.as_ref()) {
            if !projects.iter().any(|project| fold(&project.name) == fold(name)) {
                let color = source
                    .iter()
                    .find(|project| fold(&project.name) == fold(name))
                    .map(|project| project.color.clone())
                    .unwrap_or_else(|| next_project_color(&projects));
                projects.push(TaskBoardProjectDto { name: name.clone(), color });
            }
        }
    }
    let members = (members.len() > known_members).then_some(members);
    let projects = (projects.len() > known_projects).then_some(projects);
    (members.is_some() || projects.is_some()).then(|| people_update(board_id, members, projects, Vec::new(), Vec::new()))
}

fn people_update(
    board_id: &str,
    members: Option<Vec<TaskBoardMemberDto>>,
    projects: Option<Vec<TaskBoardProjectDto>>,
    removed_members: Vec<String>,
    removed_projects: Vec<String>,
) -> TaskMutationDto {
    TaskMutationDto::UpdateBoardPeople { board_id: board_id.to_string(), members, projects, removed_members, removed_projects }
}

/// A state change with its running time; finish and cancel can be undone.
fn transition(ticket: &TaskTicketDto, state: TaskState, now_ms: i64) -> BoardIntentOutcome {
    if ticket.summary.state == state {
        return BoardIntentOutcome::default();
    }
    let fields = if state == TaskState::Completed { finish_fields(ticket, now_ms) } else { state_change_fields(ticket, state, now_ms) };
    with_undo(ticket, Some(state), vec![update(&ticket.summary.ticket_id, fields)])
}

/// A copy right below the source with «(copia)», no hours, the same people,
/// project and dependencies, and its subtasks unchecked.
fn duplicate(
    resolver: &BoardResolver<'_>,
    source: &TaskTicketDto,
    new_id: &mut dyn FnMut() -> String,
) -> Result<BoardIntentOutcome, BackendError> {
    let snapshot = resolver.library();
    if source.summary.parent_ticket_id.is_some() {
        return Err(invalid("Las subtareas no se duplican solas: duplicá su tarea."));
    }
    let copy_id = new_id();
    let siblings = siblings(snapshot, &source.summary.board_id, None, "");
    let place = siblings.iter().position(|ticket| ticket.summary.ticket_id == source.summary.ticket_id).map_or(siblings.len(), |place| place + 1);
    let (order, moved) = order_at(&siblings, place);
    // The copy starts the workflow over.
    let workflow = source
        .workflow
        .as_ref()
        .map(|state| snapshot.config.workflows.iter().find(|workflow| workflow.id == state.workflow_id).map(TaskWorkflowStateDto::start));
    let state = if source.summary.state == TaskState::Blocked { TaskState::Blocked } else { TaskState::Pending };
    let mut mutations = arrange(moved).into_iter().collect::<Vec<_>>();
    mutations.extend([
        TaskMutationDto::DuplicateTicket {
            ticket_id: source.summary.ticket_id.clone(),
            new_ticket_id: copy_id.clone(),
            title: Some(format!("{} (copia)", source.summary.title).chars().take(180).collect()),
        },
        update(
            &copy_id,
            TaskUpdateFieldsDto {
                state: Some(state),
                dedicated_hours: Some(0.0),
                deviation_hours: Some(0.0),
                started_at_unix_ms: Some(None),
                closed_at_unix_ms: Some(None),
                order: Some(order),
                workflow,
                ..TaskUpdateFieldsDto::default()
            },
        ),
    ]);
    let mut children = snapshot
        .tickets
        .iter()
        .filter(|ticket| ticket.summary.parent_ticket_id.as_deref() == Some(source.summary.ticket_id.as_str()))
        .collect::<Vec<_>>();
    children.sort_by(|left, right| left.order.total_cmp(&right.order).then_with(|| left.summary.title.cmp(&right.summary.title)));
    for (index, child) in children.into_iter().enumerate() {
        mutations.push(TaskMutationDto::AddSubtask {
            parent_ticket_id: copy_id.clone(),
            ticket_id: new_id(),
            title: child.summary.title.clone(),
            content: child.content.clone(),
            priority: child.summary.priority,
            order: Some((index as f64 + 1.0) * ORDER_STEP),
        });
    }
    Ok(BoardIntentOutcome { mutations, undo: None, focus_ticket_id: Some(copy_id) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_manager_tools::{
        InMemoryTaskManager, TaskBoardDto, TaskManagerContextDto, TaskManagerMutationPort,
        TaskManagerSnapshotReadDto, TaskMutationApplyRequestDto, TaskMutationRequestDto, TaskTicketSummaryDto,
    };
    use crate::task_manager_ui::resolve_board_intent_outcome;

    const HOUR: i64 = 3_600_000;

    fn ticket(id: &str, title: &str, order: f64) -> TaskTicketDto {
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
            tags: Vec::new(),
            dependencies: Vec::new(),
            checklist: Vec::new(),
            start_date: String::new(),
            end_date: String::new(),
            dynamic_end_date: true,
            dedicated_hours: 1.0,
            estimated_hours: 4.0,
            deviation_hours: 0.0,
            order,
            context: None,
            related_documents: Vec::new(),
            related_tasks: Vec::new(),
            project: None,
            assignees: vec!["Doris".into()],
            started_at_unix_ms: None,
            closed_at_unix_ms: None,
            block_note: None,
            workflow: None,
        }
    }

    fn setup() -> (InMemoryTaskManager, TaskManagerContextDto) {
        let manager = InMemoryTaskManager::new();
        manager.add_library("lib").unwrap();
        manager.add_user("lib", "user-owner").unwrap();
        for (order, id) in ["work", "home"].into_iter().enumerate() {
            manager
                .seed_board(TaskBoardDto {
                    library_id: "lib".into(),
                    board_id: id.into(),
                    name: id.into(),
                    color: "#123456".into(),
                    context: None,
                    revision: 1,
                    order: order as u32,
                })
                .unwrap();
        }
        manager.seed_ticket(ticket("a", "Informe", 10.0)).unwrap();
        manager.seed_ticket(ticket("b", "Revisión", 20.0)).unwrap();
        let mut child = ticket("a1", "Primer paso", 10.0);
        child.summary.parent_ticket_id = Some("a".into());
        child.summary.state = TaskState::Completed;
        manager.seed_ticket(child).unwrap();
        (manager, TaskManagerContextDto::new("lib", "user-owner").unwrap())
    }

    fn viewer() -> BoardViewer {
        BoardViewer { name: Some("Gabriel".into()), owner_name: Some("Gabriel".into()), today: None }
    }

    fn run(
        manager: &InMemoryTaskManager,
        context: &TaskManagerContextDto,
        intent: TaskBoardIntent,
        now: i64,
    ) -> Result<BoardIntentOutcome, BackendError> {
        let read = TaskManagerSnapshotReadDto::from_snapshot(context.clone(), manager.read_snapshot(context)?)?;
        let mut counter = 0;
        let mut new_id = || {
            counter += 1;
            format!("new-{counter}")
        };
        let outcome = resolve_board_intent_outcome(&read, &intent, &mut new_id, now, &viewer())?;
        apply(manager, context, outcome.mutations.clone())?;
        Ok(outcome)
    }

    fn apply(manager: &InMemoryTaskManager, context: &TaskManagerContextDto, mutations: Vec<TaskMutationDto>) -> Result<(), BackendError> {
        static OPERATION: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        for mutation in mutations {
            let key = format!("op-{}", OPERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
            manager.preview_mutation(&TaskMutationRequestDto {
                context: context.clone(),
                operation_id: key.clone(),
                idempotency_key: key.clone(),
                mutation,
            })?;
            manager.apply_mutation(&TaskMutationApplyRequestDto {
                context: context.clone(),
                operation_id: key.clone(),
                idempotency_key: key,
                confirmed: true,
            })?;
        }
        Ok(())
    }

    fn get(manager: &InMemoryTaskManager, context: &TaskManagerContextDto, id: &str) -> TaskTicketDto {
        manager
            .read_snapshot(context)
            .unwrap()
            .tickets
            .into_iter()
            .find(|ticket| ticket.summary.ticket_id == id)
            .unwrap()
    }

    fn path(id: &str) -> String {
        format!("task-manager/tasks/work/{id}.md")
    }

    #[test]
    fn the_running_time_adds_up_when_the_task_pauses() {
        let (manager, context) = setup();
        run(&manager, &context, TaskBoardIntent::StartTask { task_path: path("a") }, 0).unwrap();
        let running = get(&manager, &context, "a");
        assert_eq!((running.summary.state, running.started_at_unix_ms), (TaskState::InProgress, Some(0)));
        run(&manager, &context, TaskBoardIntent::PauseTask { task_path: path("a") }, 2 * HOUR).unwrap();
        let paused = get(&manager, &context, "a");
        assert_eq!((paused.summary.state, paused.dedicated_hours, paused.started_at_unix_ms), (TaskState::Pending, 3.0, None));
    }

    #[test]
    fn finishing_can_be_undone_as_it_was() {
        let (manager, context) = setup();
        run(&manager, &context, TaskBoardIntent::StartTask { task_path: path("a") }, 0).unwrap();
        let outcome = run(&manager, &context, TaskBoardIntent::FinishTask { task_path: path("a") }, HOUR).unwrap();
        let finished = get(&manager, &context, "a");
        assert_eq!(
            (finished.summary.state, finished.dedicated_hours, finished.closed_at_unix_ms),
            (TaskState::Completed, 2.0, Some(HOUR))
        );
        let undo = outcome.undo.unwrap();
        assert_eq!((undo.kind, undo.title.as_str()), (BoardUndoKind::Finish, "Informe"));
        apply(&manager, &context, undo.mutations).unwrap();
        let back = get(&manager, &context, "a");
        assert_eq!(
            (back.summary.state, back.dedicated_hours, back.started_at_unix_ms, back.closed_at_unix_ms),
            (TaskState::InProgress, 1.0, Some(0), None)
        );
    }

    #[test]
    fn a_deleted_task_comes_back_with_the_same_id() {
        let (manager, context) = setup();
        let outcome = run(&manager, &context, TaskBoardIntent::DeleteTask { task_path: path("b") }, 0).unwrap();
        assert!(manager.read_snapshot(&context).unwrap().tickets.iter().all(|ticket| ticket.summary.ticket_id != "b"));
        apply(&manager, &context, outcome.undo.unwrap().mutations).unwrap();
        assert_eq!(get(&manager, &context, "b").summary.title, "Revisión");
    }

    /// Open tasks of `work` as they are listed.
    fn listed(manager: &InMemoryTaskManager, context: &TaskManagerContextDto) -> Vec<String> {
        let snapshot = manager.read_snapshot(context).unwrap();
        siblings(&snapshot, "work", None, "").into_iter().map(|ticket| ticket.summary.ticket_id.clone()).collect()
    }

    fn place(id: &str, shown: &[&str], state: Option<TaskState>) -> TaskBoardIntent {
        TaskBoardIntent::PlaceTask { task_path: path(id), ordered_paths: shown.iter().map(|id| path(id)).collect(), state }
    }

    #[test]
    fn dropping_a_task_in_a_column_gives_it_that_state() {
        let (manager, context) = setup();
        run(&manager, &context, TaskBoardIntent::StartTask { task_path: path("b") }, 0).unwrap();
        run(&manager, &context, place("b", &["b"], Some(TaskState::Blocked)), HOUR).unwrap();
        let blocked = get(&manager, &context, "b");
        assert_eq!(
            (blocked.summary.state, blocked.dedicated_hours, blocked.started_at_unix_ms),
            (TaskState::Blocked, 2.0, None)
        );
        // In «Completado» it finishes, with undo, and keeps its place.
        let outcome = run(&manager, &context, place("b", &["b"], Some(TaskState::Completed)), HOUR).unwrap();
        assert_eq!(outcome.undo.as_ref().map(|undo| undo.kind), Some(BoardUndoKind::Finish));
        assert_eq!(get(&manager, &context, "b").closed_at_unix_ms, Some(HOUR));
        apply(&manager, &context, outcome.undo.unwrap().mutations).unwrap();
        assert_eq!(get(&manager, &context, "b").summary.state, TaskState::Blocked);
        assert!(run(&manager, &context, place("b", &["b", "a1"], None), 0).is_err(), "a subtask is not a sibling");
    }

    #[test]
    fn what_starts_or_is_urgent_goes_first() {
        let (manager, context) = setup();
        assert_eq!(listed(&manager, &context), ["a", "b"]);
        run(&manager, &context, TaskBoardIntent::StartTask { task_path: path("b") }, 0).unwrap();
        assert_eq!(listed(&manager, &context), ["b", "a"]);
        run(&manager, &context, TaskBoardIntent::MarkUrgent { task_path: path("a") }, 7).unwrap();
        let urgent = get(&manager, &context, "a");
        assert_eq!(
            (urgent.summary.priority, urgent.summary.state, urgent.started_at_unix_ms),
            (TaskPriority::Urgent, TaskState::InProgress, Some(7))
        );
        assert_eq!(listed(&manager, &context), ["a", "b"]);
        // It is already first: nothing else moves.
        let again = run(&manager, &context, TaskBoardIntent::MarkUrgent { task_path: path("a") }, 9).unwrap();
        assert!(again.mutations.is_empty());
        run(&manager, &context, TaskBoardIntent::ChangeState { task_path: path("b"), state: TaskState::Blocked }, 9).unwrap();
        run(&manager, &context, TaskBoardIntent::MarkUrgent { task_path: path("b") }, 9).unwrap();
        assert_eq!(get(&manager, &context, "b").summary.state, TaskState::Blocked);
    }

    #[test]
    fn placing_takes_the_gap_or_numbers_the_whole_list_again() {
        let (manager, context) = setup();
        manager.seed_ticket(ticket("c", "Cierre", 20.0)).unwrap();
        assert_eq!(listed(&manager, &context), ["a", "c", "b"]);
        let moved = run(&manager, &context, place("b", &["a", "b", "c"], None), 0).unwrap();
        assert_eq!(moved.mutations.len(), 1);
        assert_eq!(get(&manager, &context, "b").order, 15.0);
        // `a` and `c` have the same order: there is no room between them, and
        // `b`, which the column does not show, keeps its place too.
        for (id, order) in [("a", 20.0), ("b", 20.0), ("c", 20.0)] {
            let fields = TaskUpdateFieldsDto { order: Some(order), ..TaskUpdateFieldsDto::default() };
            apply(&manager, &context, vec![update(id, fields)]).unwrap();
        }
        manager.seed_ticket(ticket("d", "Zeta", 90.0)).unwrap();
        assert_eq!(listed(&manager, &context), ["c", "a", "b", "d"]);
        run(&manager, &context, place("d", &["c", "d", "a"], None), 0).unwrap();
        assert_eq!(listed(&manager, &context), ["c", "d", "a", "b"]);
        let orders = ["c", "d", "a", "b"].map(|id| get(&manager, &context, id).order);
        assert_eq!(orders, [10.0, 20.0, 30.0, 40.0]);
        // Before the first one, never below zero.
        run(&manager, &context, place("b", &["b", "c"], None), 0).unwrap();
        assert_eq!(get(&manager, &context, "b").order, 5.0);
        let same = run(&manager, &context, place("b", &["b", "c"], None), 0).unwrap();
        assert!(same.mutations.is_empty());
    }

    #[test]
    fn finishing_without_dedicated_hours_takes_the_estimate() {
        let (manager, context) = setup();
        let none = TaskBoardIntent::SetTaskTime { task_path: path("a"), estimated_hours: None, dedicated_hours: Some(0.0) };
        run(&manager, &context, none, 0).unwrap();
        let outcome = run(&manager, &context, TaskBoardIntent::FinishTask { task_path: path("a") }, 0).unwrap();
        assert_eq!(get(&manager, &context, "a").dedicated_hours, 4.0);
        apply(&manager, &context, outcome.undo.unwrap().mutations).unwrap();
        assert_eq!(get(&manager, &context, "a").dedicated_hours, 0.0);
        // Hours somebody did are not replaced.
        run(&manager, &context, TaskBoardIntent::FinishTask { task_path: path("b") }, 0).unwrap();
        assert_eq!(get(&manager, &context, "b").dedicated_hours, 1.0);
    }

    #[test]
    fn a_task_changes_board_with_its_subtasks_and_people() {
        let (manager, context) = setup();
        run(&manager, &context, TaskBoardIntent::AddBoardMember { board: "home".into(), name: "Ana".into() }, 0).unwrap();
        run(&manager, &context, TaskBoardIntent::SetTaskProject { task_path: path("a"), project: "Remesas".into() }, 0).unwrap();
        let subtask = TaskBoardIntent::MoveTaskToBoard { task_path: path("a1"), board: "home".into() };
        assert!(run(&manager, &context, subtask, 0).is_err());
        run(&manager, &context, TaskBoardIntent::MoveTaskToBoard { task_path: path("a"), board: "HOME".into() }, 0).unwrap();
        for id in ["a", "a1"] {
            assert_eq!(get(&manager, &context, id).summary.board_id, "home");
        }
        assert_eq!(listed(&manager, &context), ["b"]);
        let snapshot = manager.read_snapshot(&context).unwrap();
        let people = board_members(&snapshot, "home", None).into_iter().map(|member| member.name).collect::<Vec<_>>();
        assert!(people.contains(&"Doris".to_string()), "{people:?}");
        assert_eq!(board_projects(&snapshot, "home")[0].name, "Remesas");
    }

    #[test]
    fn boards_take_the_order_the_person_gives_them() {
        let (manager, context) = setup();
        let order = |manager: &InMemoryTaskManager| board_order(&manager.read_snapshot(&context).unwrap());
        assert_eq!(order(&manager), ["work", "home"]);
        run(&manager, &context, TaskBoardIntent::MoveBoard { name: "home".into(), direction: "up".into() }, 0).unwrap();
        assert_eq!(order(&manager), ["home", "work"]);
        let first = TaskBoardIntent::MoveBoard { name: "home".into(), direction: "up".into() };
        assert!(run(&manager, &context, first, 0).unwrap().mutations.is_empty());
        run(&manager, &context, TaskBoardIntent::ReorderBoards { names: vec!["work".into()] }, 0).unwrap();
        assert_eq!(order(&manager), ["work", "home"]);
    }

    #[test]
    fn a_task_follows_its_workflow_and_a_copy_starts_it_over() {
        let (manager, context) = setup();
        let workflow: TaskWorkflowDto = serde_json::from_value(serde_json::json!({
            "id": "", "name": "Salida", "start": "check",
            "nodes": [
                {"id": "check", "type": "step", "label": "Validar", "next": "ok"},
                {"id": "ok", "type": "decision", "label": "¿Funciona?", "branches": [{"label": "Sí"}, {"label": "No", "next": "check"}]},
            ],
        }))
        .unwrap();
        run(&manager, &context, TaskBoardIntent::SaveWorkflow { workflow }, 0).unwrap();
        let assign = |id: &str| TaskBoardIntent::SetTaskWorkflow { task_path: path("a"), workflow_id: id.into() };
        assert!(run(&manager, &context, assign("otro"), 0).is_err());
        run(&manager, &context, assign("salida"), 0).unwrap();
        let current = |id: &str| get(&manager, &context, id).workflow.and_then(|state| state.current);
        assert_eq!(current("a").as_deref(), Some("check"));
        let advance = |branch: Option<&str>| TaskBoardIntent::AdvanceWorkflow { task_path: path("a"), branch: branch.map(str::to_string) };
        run(&manager, &context, advance(None), 1).unwrap();
        assert!(run(&manager, &context, advance(None), 2).is_err(), "a decision needs an answer");
        run(&manager, &context, advance(Some("No")), 2).unwrap();
        assert_eq!(current("a").as_deref(), Some("check"));
        run(&manager, &context, TaskBoardIntent::GoToWorkflowStep { task_path: path("a"), step_id: "ok".into() }, 3).unwrap();
        run(&manager, &context, advance(Some("Sí")), 4).unwrap();
        let finished = get(&manager, &context, "a").workflow.unwrap();
        assert_eq!((finished.current, finished.history.len()), (None, 4));
        let copy = run(&manager, &context, TaskBoardIntent::DuplicateTask { task_path: path("a") }, 5).unwrap();
        let copy = get(&manager, &context, &copy.focus_ticket_id.unwrap()).workflow.unwrap();
        assert_eq!((copy.current.as_deref(), copy.history.len()), (Some("check"), 0));
        run(&manager, &context, assign(""), 6).unwrap();
        assert!(get(&manager, &context, "a").workflow.is_none());
        run(&manager, &context, TaskBoardIntent::DeleteWorkflow { workflow_id: "salida".into() }, 7).unwrap();
        assert!(manager.read_snapshot(&context).unwrap().config.workflows.is_empty());
    }

    #[test]
    fn a_duplicate_copies_people_and_unchecked_subtasks_without_hours() {
        let (manager, context) = setup();
        let outcome = run(&manager, &context, TaskBoardIntent::DuplicateTask { task_path: path("a") }, 0).unwrap();
        let copy_id = outcome.focus_ticket_id.unwrap();
        let copy = get(&manager, &context, &copy_id);
        assert_eq!(copy.summary.title, "Informe (copia)");
        assert_eq!((copy.dedicated_hours, copy.order, copy.assignees.clone()), (0.0, 15.0, vec!["Doris".to_string()]));
        let children = manager
            .read_snapshot(&context)
            .unwrap()
            .tickets
            .into_iter()
            .filter(|ticket| ticket.summary.parent_ticket_id.as_deref() == Some(copy_id.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(children.len(), 1);
        assert_eq!((children[0].summary.title.as_str(), children[0].summary.state), ("Primer paso", TaskState::Pending));
    }

    #[test]
    fn people_must_belong_to_the_board_and_unknown_projects_are_created() {
        let (manager, context) = setup();
        let nobody = TaskBoardIntent::SetTaskPeople { task_path: path("a"), people: vec!["Nadie".into()] };
        assert!(run(&manager, &context, nobody, 0).is_err());
        let people = TaskBoardIntent::SetTaskPeople { task_path: path("a"), people: vec!["gabriel".into(), "Doris".into()] };
        run(&manager, &context, people, 0).unwrap();
        assert_eq!(get(&manager, &context, "a").assignees, vec!["Gabriel".to_string(), "Doris".to_string()]);
        run(&manager, &context, TaskBoardIntent::SetTaskProject { task_path: path("a"), project: " Remesas ".into() }, 0).unwrap();
        let snapshot = manager.read_snapshot(&context).unwrap();
        assert_eq!(board_projects(&snapshot, "work")[0].name, "Remesas");
        assert_eq!(get(&manager, &context, "a").project.as_deref(), Some("Remesas"));
    }

    #[test]
    fn removing_people_and_projects_clears_them_from_the_tasks() {
        let (manager, context) = setup();
        run(&manager, &context, TaskBoardIntent::SetTaskProject { task_path: path("a"), project: "Remesas".into() }, 0).unwrap();
        let owner = TaskBoardIntent::RemoveBoardMember { board: "work".into(), name: "Gabriel".into() };
        assert!(run(&manager, &context, owner, 0).is_err());
        run(&manager, &context, TaskBoardIntent::RemoveBoardMember { board: "work".into(), name: "doris".into() }, 0).unwrap();
        run(&manager, &context, TaskBoardIntent::RemoveBoardProject { board: "work".into(), name: "remesas".into() }, 0).unwrap();
        let ticket = get(&manager, &context, "a");
        assert!(ticket.assignees.is_empty());
        assert_eq!(ticket.project, None);
        let snapshot = manager.read_snapshot(&context).unwrap();
        assert_eq!(board_members(&snapshot, "work", None).len(), 1);
        let duplicate = TaskBoardIntent::AddBoardMember { board: "work".into(), name: "GABRIEL".into() };
        assert!(run(&manager, &context, duplicate, 0).is_err());
    }

    #[test]
    fn a_dependency_that_closes_a_cycle_is_rejected() {
        let (manager, context) = setup();
        let first = TaskBoardIntent::SetDependencies { task_path: path("a"), dependency_paths: vec![path("b")] };
        run(&manager, &context, first, 0).unwrap();
        assert_eq!(get(&manager, &context, "a").dependencies, vec!["b".to_string()]);
        let cycle = TaskBoardIntent::SetDependencies { task_path: path("b"), dependency_paths: vec![path("a")] };
        let error = run(&manager, &context, cycle, 0).unwrap_err();
        assert!(error.message.contains("Crearía un ciclo"));
    }

    #[test]
    fn the_running_time_follows_a_new_dedicated_total() {
        let (manager, context) = setup();
        run(&manager, &context, TaskBoardIntent::StartTask { task_path: path("a") }, 0).unwrap();
        let time = TaskBoardIntent::SetTaskTime { task_path: path("a"), estimated_hours: Some(8.0), dedicated_hours: Some(5.0) };
        run(&manager, &context, time, HOUR).unwrap();
        let ticket = get(&manager, &context, "a");
        assert_eq!((ticket.estimated_hours, ticket.dedicated_hours, ticket.started_at_unix_ms), (8.0, 5.0, Some(HOUR)));
        assert_eq!(live_dedicated_hours(&ticket, 2 * HOUR), 6.0);
        assert_eq!(initials("Doris Moreno Vera"), "DM");
        assert_eq!(initials("Gabriel"), "GA");
    }
}
