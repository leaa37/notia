//! Task Manager as the interface sees it.
//!
//! The interface names boards and tasks the way the Markdown workspace
//! shows them: board names and ticket paths. This module is the single
//! place that resolves those names to store identities, applies the board
//! rules (default board, name sanitation, duplicate names, activity hours,
//! default context, Pomodoro accounting) and projects a snapshot into the
//! view the interface renders: the Table lists every board with its tasks
//! and the Kanban board shows one board with a column per state. The
//! interface only sends intents and renders [`TaskBoardViewDto`].

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::error::{BackendError, BackendErrorCode};
use crate::pomodoro_log::{PomodoroEntryDto, PomodoroEntryInput};
use crate::task_board_actions::{
    board_members, board_plan, board_projects, bottom_order, initials, listed_order, next_member_color,
    next_project_color, order_at, resolve_board_actions, siblings, BoardIntentOutcome, BoardViewer,
};
use crate::task_board_plan::{
    date_range, day_month, fold, hours_label, TaskBoardPlanDto, BOARD_PALETTE, BOARD_PALETTE_NAMES,
};
use crate::task_manager_tools::{
    TaskBoardDto, TaskManagerLibrarySnapshotDto, TaskManagerSnapshotReadDto, TaskMutationDto, TaskPriority,
    TaskState, TaskTicketDto, TaskUpdateFieldsDto, TaskWorkflowDto, TaskWorkflowStateDto,
};
use crate::task_workflow::{workflow_chip, TaskWorkflowChipDto};

pub const DEFAULT_BOARD_NAME: &str = "default";
pub const DEFAULT_BOARD_COLOR: &str = "#2e6db0";
pub const DEFAULT_CONTEXT_TAG: &str = "#Personal";
pub const FINISHED_PANEL_ID: &str = "__finished__";
pub const CANCELLED_PANEL_ID: &str = "__cancelled__";
/// The Table: the open tasks of every board.
pub const TABLE_PANEL_ID: &str = "__table__";
const MAX_ACTIVITY_HOURS: f64 = 24.0;
/// Gap between consecutive task orders, so a move usually rewrites one task.
pub(crate) const ORDER_STEP: f64 = 10.0;

// ---------------------------------------------------------------------------
// View
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBoardSettingsDto {
    pub name: String,
    pub color: String,
    pub activity_hours_per_day: f64,
    pub contexto: String,
    pub plan: TaskBoardPlanDto,
    pub members: Vec<TaskBoardMemberViewDto>,
    pub projects: Vec<TaskBoardProjectViewDto>,
    pub counts: TaskBoardCountsDto,
    pub next_member_color: String,
    pub next_project_color: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBoardMemberViewDto {
    pub name: String,
    pub color: String,
    pub initials: String,
    pub is_owner: bool,
    pub is_me: bool,
    pub task_count: usize,
    /// «Vos · Propietario», «Propietario», «Vos · Miembro» or «Miembro».
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBoardProjectViewDto {
    pub name: String,
    pub color: String,
    pub task_count: usize,
}

/// Open root tasks of a board.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBoardCountsDto {
    pub active: usize,
    pub in_progress: usize,
    pub pending: usize,
}

/// A state of the tasks: the columns every board has, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStateColumnDto {
    pub state: TaskState,
    /// Names the color of the column (`pending`, `in-progress`…).
    pub key: String,
    pub label: String,
    /// Finished and cancelled tasks.
    pub archived: bool,
}

/// The tasks of a board, by path. Subtasks are listed by their task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBoardListDto {
    pub board: String,
    /// Open tasks in the order the person gave them.
    pub open_paths: Vec<String>,
    /// Finished and cancelled tasks, newest first.
    pub closed_paths: Vec<String>,
}

/// A person on a task, with the board's color for them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPersonChipDto {
    pub name: String,
    pub initials: String,
    pub color: String,
    pub is_me: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPaletteColorDto {
    pub name: String,
    pub color: String,
}

/// A row of Completadas or Canceladas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskArchiveRowDto {
    pub task_path: String,
    pub path: String,
    pub title: String,
    pub board: String,
    pub board_color: Option<String>,
    pub priority: TaskPriority,
    pub project: Option<String>,
    pub assignees: Vec<String>,
    pub hours_label: Option<String>,
    pub period: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskArchiveDto {
    pub finished: Vec<TaskArchiveRowDto>,
    pub cancelled: Vec<TaskArchiveRowDto>,
}

/// One task card, named like the Markdown frontmatter names it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskItemViewDto {
    pub id: String,
    /// Logical path, the identity every intent uses.
    pub file_path: String,
    /// Path of the ticket as the explorer shows it (to open it).
    pub path: String,
    pub file_name: String,
    pub title: String,
    pub detail: String,
    pub state: TaskState,
    pub start_date: String,
    pub end_date: String,
    pub dynamic_end_date: bool,
    pub board: String,
    pub priority: TaskPriority,
    pub dedicated_hours: f64,
    pub estimated_hours: f64,
    pub deviation_hours: f64,
    /// Logical path of its task; none for a task.
    pub parent_path: Option<String>,
    pub order: f64,
    pub preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contexto: Option<String>,
    pub related_documents: Vec<String>,
    pub related_tasks: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub assignees: Vec<String>,
    pub project_color: Option<String>,
    pub people: Vec<TaskPersonChipDto>,
    /// Set while the task is running.
    pub started_at_unix_ms: Option<i64>,
    pub block_note: String,
    /// Logical paths of the tasks it waits for.
    pub dependencies: Vec<String>,
    /// Subtasks in their order, the cancelled ones too.
    pub subtask_paths: Vec<String>,
    pub subtask_done: usize,
    pub subtask_total: usize,
    pub workflow: Option<TaskWorkflowChipDto>,
}

/// Everything the board renders, derived from one snapshot generation.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBoardViewDto {
    pub generation: u64,
    pub boards: Vec<TaskBoardSettingsDto>,
    pub columns: Vec<TaskStateColumnDto>,
    /// The tasks of each board, in the order of `boards`.
    pub lists: Vec<TaskBoardListDto>,
    pub tasks: Vec<TaskItemViewDto>,
    pub pomodoro_entries: Vec<PomodoroEntryDto>,
    /// Ticket paths of each panel (board name, table, finished or
    /// cancelled), as the explorer shows them; the chat scope of the visible
    /// panel.
    pub panel_paths: BTreeMap<String, Vec<String>>,
    pub archive: TaskArchiveDto,
    pub finished_count: usize,
    pub cancelled_count: usize,
    pub palette: Vec<TaskPaletteColorDto>,
    /// Workflow templates of the library.
    pub workflows: Vec<TaskWorkflowDto>,
}

/// Replaces the logical ticket paths meant for display with the paths the
/// client shows (explorer paths, or the published alias).
pub fn show_board_paths(view: &mut TaskBoardViewDto, visible: impl Fn(&str) -> String) {
    for task in &mut view.tasks {
        task.path = visible(&task.file_path);
    }
    for paths in view.panel_paths.values_mut() {
        for path in paths.iter_mut() {
            *path = visible(path);
        }
    }
    for row in view.archive.finished.iter_mut().chain(view.archive.cancelled.iter_mut()) {
        row.path = visible(&row.task_path);
    }
}

fn file_name_of(logical_path: &str) -> String {
    let name = logical_path.rsplit('/').next().unwrap_or_default();
    name.strip_suffix(".md")
        .or_else(|| name.strip_suffix(".MD"))
        .unwrap_or(name)
        .to_string()
}

pub(crate) fn activity_hours(snapshot: &TaskManagerLibrarySnapshotDto, board: &TaskBoardDto) -> f64 {
    let hours = &snapshot.config.activity_hours_per_day;
    hours
        .get(&board.board_id)
        .or_else(|| hours.get(&board.name))
        .copied()
        .unwrap_or(MAX_ACTIVITY_HOURS)
}

/// Projects a snapshot into the view of the Task Manager, with the boards
/// in the order the person gave them.
pub fn project_board_view(
    snapshot: &TaskManagerLibrarySnapshotDto,
    pomodoro_entries: Vec<PomodoroEntryDto>,
) -> TaskBoardViewDto {
    project_board_view_for(snapshot, pomodoro_entries, &BoardViewer::default())
}

/// Newest closed first; without a date, by title.
fn closed_order(left: &&TaskTicketDto, right: &&TaskTicketDto) -> std::cmp::Ordering {
    right
        .closed_at_unix_ms
        .unwrap_or(0)
        .cmp(&left.closed_at_unix_ms.unwrap_or(0))
        .then_with(|| right.end_date.cmp(&left.end_date))
        .then_with(|| left.summary.title.cmp(&right.summary.title))
}

/// The states every board has as columns.
pub fn state_columns() -> Vec<TaskStateColumnDto> {
    TaskState::COLUMNS
        .iter()
        .map(|state| TaskStateColumnDto {
            state: *state,
            key: state.key().to_string(),
            label: state.label().to_string(),
            archived: state.is_archived(),
        })
        .collect()
}

/// View for a person: their name marks «vos».
pub fn project_board_view_for(
    snapshot: &TaskManagerLibrarySnapshotDto,
    pomodoro_entries: Vec<PomodoroEntryDto>,
    viewer: &BoardViewer,
) -> TaskBoardViewDto {
    let is_me = |name: &str| viewer.name.as_deref().is_some_and(|me| fold(me) == fold(name));
    let members_by_board = snapshot
        .boards
        .iter()
        .map(|board| (board.board_id.clone(), board_members(snapshot, &board.board_id, viewer.owner_name.as_deref())))
        .collect::<HashMap<_, _>>();
    let projects_by_board = snapshot
        .boards
        .iter()
        .map(|board| (board.board_id.clone(), board_projects(snapshot, &board.board_id)))
        .collect::<HashMap<_, _>>();
    let open = |ticket: &&TaskTicketDto| !ticket.summary.state.is_archived();
    let path_by_id = snapshot
        .tickets
        .iter()
        .map(|ticket| (ticket.summary.ticket_id.as_str(), ticket.summary.logical_path.as_str()))
        .collect::<HashMap<_, _>>();
    let board_names = snapshot
        .boards
        .iter()
        .map(|board| (board.board_id.as_str(), board.name.as_str()))
        .collect::<HashMap<_, _>>();
    let mut children_by_parent = HashMap::<&str, Vec<&TaskTicketDto>>::new();
    for ticket in &snapshot.tickets {
        if let Some(parent) = ticket.summary.parent_ticket_id.as_deref() {
            children_by_parent.entry(parent).or_default().push(ticket);
        }
    }
    for children in children_by_parent.values_mut() {
        children.sort_by(listed_order);
    }
    let mut ordered_boards = snapshot.boards.iter().collect::<Vec<_>>();
    ordered_boards.sort_by(|left, right| left.shown_order(right));

    let boards = ordered_boards
        .iter()
        .map(|board| {
            let board_tickets = snapshot
                .tickets
                .iter()
                .filter(|ticket| ticket.summary.board_id == board.board_id)
                .filter(open)
                .collect::<Vec<_>>();
            let roots = board_tickets.iter().filter(|ticket| ticket.summary.parent_ticket_id.is_none());
            let counts = roots.fold(TaskBoardCountsDto::default(), |mut counts, ticket| {
                counts.active += 1;
                match ticket.summary.state {
                    TaskState::InProgress => counts.in_progress += 1,
                    TaskState::Pending => counts.pending += 1,
                    _ => {}
                }
                counts
            });
            let members = &members_by_board[&board.board_id];
            let projects = &projects_by_board[&board.board_id];
            TaskBoardSettingsDto {
                name: board.name.clone(),
                color: board.color.clone(),
                activity_hours_per_day: activity_hours(snapshot, board),
                contexto: board
                    .context
                    .clone()
                    .unwrap_or_else(|| DEFAULT_CONTEXT_TAG.to_string()),
                plan: board_plan(snapshot, &board.board_id),
                members: members
                    .iter()
                    .map(|member| {
                        let me = is_me(&member.name);
                        TaskBoardMemberViewDto {
                            name: member.name.clone(),
                            color: member.color.clone(),
                            initials: initials(&member.name),
                            is_owner: member.is_owner,
                            is_me: me,
                            task_count: board_tickets
                                .iter()
                                .filter(|ticket| ticket.assignees.iter().any(|name| fold(name) == fold(&member.name)))
                                .count(),
                            role: match (me, member.is_owner) {
                                (true, true) => "Vos · Propietario",
                                (false, true) => "Propietario",
                                (true, false) => "Vos · Miembro",
                                (false, false) => "Miembro",
                            }
                            .to_string(),
                        }
                    })
                    .collect(),
                projects: projects
                    .iter()
                    .map(|project| TaskBoardProjectViewDto {
                        name: project.name.clone(),
                        color: project.color.clone(),
                        task_count: board_tickets
                            .iter()
                            .filter(|ticket| ticket.project.as_deref().is_some_and(|name| fold(name) == fold(&project.name)))
                            .count(),
                    })
                    .collect(),
                counts,
                next_member_color: next_member_color(members),
                next_project_color: next_project_color(projects),
            }
        })
        .collect::<Vec<_>>();
    // A subtask whose task is gone is listed as a task.
    let is_root = |ticket: &TaskTicketDto| {
        ticket.summary.parent_ticket_id.as_deref().is_none_or(|parent| !path_by_id.contains_key(parent))
    };
    let lists = ordered_boards
        .iter()
        .map(|board| {
            let (mut closed, mut open) = snapshot
                .tickets
                .iter()
                .filter(|ticket| ticket.summary.board_id == board.board_id && is_root(ticket))
                .partition::<Vec<_>, _>(|ticket| ticket.summary.state.is_archived());
            open.sort_by(listed_order);
            closed.sort_by(closed_order);
            let paths = |tickets: Vec<&TaskTicketDto>| tickets.iter().map(|ticket| ticket.summary.logical_path.clone()).collect();
            TaskBoardListDto { board: board.name.clone(), open_paths: paths(open), closed_paths: paths(closed) }
        })
        .collect::<Vec<_>>();

    let mut panel_paths = BTreeMap::<String, Vec<String>>::new();
    let tasks = snapshot
        .tickets
        .iter()
        .map(|ticket| {
            let summary = &ticket.summary;
            let board = board_names
                .get(summary.board_id.as_str())
                .map(|name| name.to_string())
                .unwrap_or_else(|| summary.board_id.clone());
            let panel = match summary.state {
                TaskState::Completed => FINISHED_PANEL_ID.to_string(),
                TaskState::Cancelled => CANCELLED_PANEL_ID.to_string(),
                _ => {
                    panel_paths.entry(TABLE_PANEL_ID.to_string()).or_default().push(summary.logical_path.clone());
                    board.clone()
                }
            };
            panel_paths
                .entry(panel)
                .or_default()
                .push(summary.logical_path.clone());
            let members = members_by_board.get(&summary.board_id);
            let member_color = |name: &str| {
                members
                    .and_then(|members| members.iter().find(|member| fold(&member.name) == fold(name)))
                    .map(|member| member.color.clone())
                    .unwrap_or_else(|| BOARD_PALETTE[7].to_string())
            };
            let project_color = ticket.project.as_deref().map(|project| {
                projects_by_board
                    .get(&summary.board_id)
                    .and_then(|projects| projects.iter().find(|candidate| fold(&candidate.name) == fold(project)))
                    .map(|candidate| candidate.color.clone())
                    .unwrap_or_else(|| BOARD_PALETTE[7].to_string())
            });
            let children = children_by_parent.get(summary.ticket_id.as_str()).map(Vec::as_slice).unwrap_or_default();
            TaskItemViewDto {
                project_color,
                people: ticket
                    .assignees
                    .iter()
                    .map(|name| TaskPersonChipDto {
                        name: name.clone(),
                        initials: initials(name),
                        color: member_color(name),
                        is_me: is_me(name),
                    })
                    .collect(),
                started_at_unix_ms: ticket.started_at_unix_ms.filter(|_| summary.state == TaskState::InProgress),
                block_note: ticket.block_note.clone().unwrap_or_default(),
                dependencies: ticket
                    .dependencies
                    .iter()
                    .filter_map(|id| path_by_id.get(id.as_str()).map(|path| path.to_string()))
                    .collect(),
                subtask_done: children.iter().filter(|child| child.summary.state == TaskState::Completed).count(),
                subtask_total: children.iter().filter(|child| child.summary.state != TaskState::Cancelled).count(),
                subtask_paths: children.iter().map(|child| child.summary.logical_path.clone()).collect(),
                workflow: ticket.workflow.as_ref().map(|state| workflow_chip(&snapshot.config.workflows, state)),
                id: summary.ticket_id.clone(),
                file_path: summary.logical_path.clone(),
                path: summary.logical_path.clone(),
                file_name: file_name_of(&summary.logical_path),
                title: summary.title.clone(),
                detail: ticket.content.clone(),
                state: summary.state,
                start_date: ticket.start_date.clone(),
                end_date: ticket.end_date.clone(),
                dynamic_end_date: ticket.dynamic_end_date,
                board,
                priority: summary.priority,
                dedicated_hours: ticket.dedicated_hours,
                estimated_hours: ticket.estimated_hours,
                deviation_hours: ticket.deviation_hours,
                parent_path: summary
                    .parent_ticket_id
                    .as_deref()
                    .and_then(|id| path_by_id.get(id).map(|path| path.to_string())),
                order: ticket.order,
                preview: summary.detail_preview.clone(),
                contexto: ticket.context.clone(),
                related_documents: ticket.related_documents.clone(),
                related_tasks: ticket.related_tasks.clone(),
                project: ticket.project.clone(),
                assignees: ticket.assignees.clone(),
            }
        })
        .collect::<Vec<_>>();
    for paths in panel_paths.values_mut() {
        paths.sort();
    }
    let archive = archive_rows(snapshot, &board_names);

    TaskBoardViewDto {
        generation: snapshot.generation,
        boards,
        columns: state_columns(),
        lists,
        tasks,
        pomodoro_entries,
        panel_paths,
        finished_count: archive.finished.len(),
        cancelled_count: archive.cancelled.len(),
        archive,
        palette: BOARD_PALETTE
            .iter()
            .zip(BOARD_PALETTE_NAMES)
            .map(|(color, name)| TaskPaletteColorDto { name: name.to_string(), color: color.to_string() })
            .collect(),
        workflows: snapshot.config.workflows.clone(),
    }
}

/// `YYYY-MM-DD` at the start of a frontmatter date.
fn leading_date(value: &str) -> Option<jiff::civil::Date> {
    value.get(..10).and_then(|text| text.parse::<jiff::civil::Date>().ok())
}

/// Finished and cancelled tasks, newest first. A subtask shows only when
/// its task is gone; otherwise it is part of its task's checklist.
fn archive_rows(snapshot: &TaskManagerLibrarySnapshotDto, board_names: &HashMap<&str, &str>) -> TaskArchiveDto {
    let ids = snapshot.tickets.iter().map(|ticket| ticket.summary.ticket_id.as_str()).collect::<HashSet<_>>();
    let board_colors = snapshot
        .boards
        .iter()
        .map(|board| (board.board_id.as_str(), board.color.as_str()))
        .collect::<HashMap<_, _>>();
    let mut rows = snapshot
        .tickets
        .iter()
        .filter(|ticket| ticket.summary.state.is_archived())
        .filter(|ticket| ticket.summary.parent_ticket_id.as_deref().is_none_or(|parent| !ids.contains(parent)))
        .collect::<Vec<_>>();
    rows.sort_by(closed_order);
    let mut archive = TaskArchiveDto::default();
    for ticket in rows {
        let hours_label = match (ticket.dedicated_hours > 0.0, ticket.estimated_hours > 0.0) {
            (_, true) => Some(format!("{} / {} h", hours_label(ticket.dedicated_hours), hours_label(ticket.estimated_hours))),
            (true, false) => Some(format!("{} h", hours_label(ticket.dedicated_hours))),
            (false, false) => None,
        };
        let start = leading_date(&ticket.start_date);
        let end = leading_date(&ticket.end_date);
        let period = match (start, end) {
            (Some(start), Some(end)) if start <= end => Some(date_range(start, end)),
            (Some(date), _) | (None, Some(date)) => Some(day_month(date)),
            _ => None,
        };
        let row = TaskArchiveRowDto {
            task_path: ticket.summary.logical_path.clone(),
            path: ticket.summary.logical_path.clone(),
            title: ticket.summary.title.clone(),
            board: board_names
                .get(ticket.summary.board_id.as_str())
                .map(|name| name.to_string())
                .unwrap_or_else(|| ticket.summary.board_id.clone()),
            board_color: board_colors.get(ticket.summary.board_id.as_str()).map(|color| color.to_string()),
            priority: ticket.summary.priority,
            project: ticket.project.clone(),
            assignees: ticket.assignees.clone(),
            hours_label,
            period,
        };
        if ticket.summary.state == TaskState::Completed {
            archive.finished.push(row);
        } else {
            archive.cancelled.push(row);
        }
    }
    archive
}

// ---------------------------------------------------------------------------
// Intents
// ---------------------------------------------------------------------------

fn default_true() -> bool {
    true
}

/// What the person did. Boards are named, tasks are identified by their
/// ticket path.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum TaskBoardIntent {
    CreateTask {
        board: String,
        title: String,
        #[serde(default)]
        detail: String,
        #[serde(default)]
        priority: Option<TaskPriority>,
        state: TaskState,
        /// Path of the task a subtask belongs to; its board is that task's.
        #[serde(default)]
        parent_path: String,
        #[serde(default)]
        end_date: String,
        #[serde(default = "default_true")]
        dynamic_end_date: bool,
        #[serde(default)]
        estimated_hours: f64,
        /// Project of the ticket; empty, none.
        #[serde(default)]
        project: String,
        #[serde(default)]
        assignees: Vec<String>,
        /// Workflow template it starts; empty, none.
        #[serde(default)]
        workflow_id: String,
    },
    ChangeState {
        task_path: String,
        state: TaskState,
    },
    ChangePriority {
        task_path: String,
        priority: TaskPriority,
    },
    /// Urgente, En progreso and first of its list.
    MarkUrgent {
        task_path: String,
    },
    DeleteTask {
        task_path: String,
    },
    AddComment {
        task_path: String,
        comment: String,
    },
    /// A task dropped among the tasks of its board (or a subtask among its
    /// siblings), or in the column of another state. `ordered_paths` is the
    /// destination list as displayed after the drop, including the moved one.
    PlaceTask {
        task_path: String,
        ordered_paths: Vec<String>,
        #[serde(default)]
        state: Option<TaskState>,
    },
    /// Takes the task and its subtasks to the end of another board.
    MoveTaskToBoard {
        task_path: String,
        board: String,
    },
    CreateBoard {
        name: String,
        #[serde(default)]
        color: String,
        activity_hours_per_day: f64,
        #[serde(default)]
        contexto: String,
        /// Workday, sprints and divisions; the workday sets the activity hours.
        #[serde(default)]
        plan: Option<TaskBoardPlanDto>,
    },
    UpdateBoard {
        previous_name: String,
        name: String,
        #[serde(default)]
        color: String,
        activity_hours_per_day: f64,
        #[serde(default)]
        contexto: String,
        #[serde(default)]
        plan: Option<TaskBoardPlanDto>,
    },
    DeleteBoard {
        name: String,
    },
    /// Moves a board one place `up` or `down`.
    MoveBoard {
        name: String,
        direction: String,
    },
    /// The boards in their new order.
    ReorderBoards {
        names: Vec<String>,
    },
    /// Starts a workflow in the task, dropping the progress of the one it
    /// had; an empty id takes it out.
    SetTaskWorkflow {
        task_path: String,
        workflow_id: String,
    },
    /// Completes the current step, or takes a branch of a decision.
    AdvanceWorkflow {
        task_path: String,
        #[serde(default)]
        branch: Option<String>,
    },
    /// Takes the task to a step of its workflow.
    GoToWorkflowStep {
        task_path: String,
        step_id: String,
    },
    /// Creates a workflow template or replaces the one with its id.
    SaveWorkflow {
        workflow: TaskWorkflowDto,
    },
    DeleteWorkflow {
        workflow_id: String,
    },
    /// En progreso and first of its list, with the time running.
    StartTask {
        task_path: String,
    },
    PauseTask {
        task_path: String,
    },
    FinishTask {
        task_path: String,
    },
    CancelTask {
        task_path: String,
    },
    UnblockTask {
        task_path: String,
    },
    RenameTask {
        task_path: String,
        title: String,
    },
    DuplicateTask {
        task_path: String,
    },
    /// An empty project takes it out; an unknown one is added to the board.
    SetTaskProject {
        task_path: String,
        project: String,
    },
    /// People of the board only.
    SetTaskPeople {
        task_path: String,
        people: Vec<String>,
    },
    SetTaskTime {
        task_path: String,
        #[serde(default)]
        estimated_hours: Option<f64>,
        #[serde(default)]
        dedicated_hours: Option<f64>,
    },
    SetBlockNote {
        task_path: String,
        note: String,
    },
    AddSubtask {
        task_path: String,
        title: String,
    },
    /// Checks or unchecks a subtask (Finalizada / Pendiente).
    ToggleSubtask {
        task_path: String,
    },
    /// Tasks it waits for; a cycle is rejected.
    SetDependencies {
        task_path: String,
        dependency_paths: Vec<String>,
    },
    /// Finished or cancelled tasks back to their column as Pendiente.
    RestoreTasks {
        task_paths: Vec<String>,
    },
    DeleteTasks {
        task_paths: Vec<String>,
    },
    /// Undoes a finish, cancel or delete; the adapter keeps the tokens.
    Undo {
        token: String,
    },
    AddBoardMember {
        board: String,
        name: String,
    },
    RemoveBoardMember {
        board: String,
        name: String,
    },
    AddBoardProject {
        board: String,
        name: String,
        #[serde(default)]
        color: String,
    },
    RemoveBoardProject {
        board: String,
        name: String,
    },
}

pub(crate) fn invalid(message: impl Into<String>) -> BackendError {
    BackendError::invalid_input(message)
}

pub(crate) fn conflict(message: impl Into<String>) -> BackendError {
    BackendError::new(BackendErrorCode::Conflict, message, false)
}

pub(crate) fn not_found(message: impl Into<String>) -> BackendError {
    BackendError::new(BackendErrorCode::NotFound, message, false)
}

fn normalize_name(value: &str) -> String {
    value.trim().to_lowercase()
}

fn normalize_path(value: &str) -> String {
    value
        .replace('\\', "/")
        .trim_matches('/')
        .to_lowercase()
}

fn paths_match(left: &str, right: &str) -> bool {
    left == right || left.ends_with(&format!("/{right}")) || right.ends_with(&format!("/{left}"))
}

/// Board names become workspace folders: separators and reserved
/// characters are replaced.
pub fn sanitize_board_name(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#' | '^' | '[' | ']' => '-',
            other => other,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// Identity of a new board: its name in lowercase, numbered when a renamed
/// board keeps that id.
pub fn new_board_id<'b>(name: &str, taken: impl Fn(&str) -> bool + 'b) -> String {
    let base = name.to_lowercase();
    if !taken(&base) {
        return base;
    }
    (2..).map(|number| format!("{base}-{number}")).find(|id| !taken(id)).unwrap_or(base)
}

/// `#Tag` without spaces; a bare word gets its `#`.
pub fn normalize_context_tag(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tag = if trimmed.starts_with('#') {
        trimmed.to_string()
    } else {
        format!("#{trimmed}")
    };
    let valid = tag.len() > 1 && !tag[1..].contains(['#']) && !tag.chars().any(char::is_whitespace);
    valid.then_some(tag)
}

fn board_color(value: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        DEFAULT_BOARD_COLOR.to_string()
    } else {
        value.to_string()
    }
}

/// Two decimals, as the board shows hours.
pub fn round_hours(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn normalize_activity_hours(value: f64) -> f64 {
    if !value.is_finite() {
        return MAX_ACTIVITY_HOURS;
    }
    round_hours(value).clamp(0.0, MAX_ACTIVITY_HOURS)
}

pub(crate) struct BoardResolver<'a> {
    read: &'a TaskManagerSnapshotReadDto,
}

impl<'a> BoardResolver<'a> {
    pub(crate) fn library(&self) -> &'a TaskManagerLibrarySnapshotDto {
        &self.read.snapshot
    }

    pub(crate) fn board(&self, name: &str) -> Result<&'a TaskBoardDto, BackendError> {
        let requested = name.trim();
        let boards = &self.library().boards;
        boards
            .iter()
            .find(|board| board.name == requested || board.board_id == requested)
            .or_else(|| {
                let normalized = normalize_name(requested);
                boards.iter().find(|board| {
                    normalize_name(&board.name) == normalized
                        || normalize_name(&board.board_id) == normalized
                })
            })
            .ok_or_else(|| not_found(format!("El tablero \"{requested}\" no existe.")))
    }

    fn board_named(&self, name: &str) -> Option<&'a TaskBoardDto> {
        let normalized = normalize_name(name);
        self.library().boards.iter().find(|board| normalize_name(&board.name) == normalized)
    }

    pub(crate) fn ticket(&self, task_path: &str) -> Result<&'a TaskTicketDto, BackendError> {
        let requested = normalize_path(task_path);
        if requested.is_empty() {
            return Err(invalid("Falta la ruta de la tarea."));
        }
        let mut ids = self
            .read
            .routes
            .iter()
            .filter(|route| route.entity_type == "ticket")
            .filter(|route| paths_match(&normalize_path(&route.logical_path), &requested))
            .map(|route| route.entity_id.as_str())
            .collect::<HashSet<_>>();
        ids.extend(
            self.library()
                .tickets
                .iter()
                .filter(|ticket| {
                    paths_match(&normalize_path(&ticket.summary.logical_path), &requested)
                })
                .map(|ticket| ticket.summary.ticket_id.as_str()),
        );
        if ids.len() > 1 {
            return Err(conflict("La ruta de la tarea es ambigua."));
        }
        let id = ids
            .into_iter()
            .next()
            .ok_or_else(|| not_found("La tarea ya no existe o no está disponible."))?;
        self.library()
            .tickets
            .iter()
            .find(|ticket| ticket.summary.ticket_id == id)
            .ok_or_else(|| not_found("La tarea ya no existe o no está disponible."))
    }

}

fn schedule_fields(
    end_date: &str,
    dynamic_end_date: bool,
    estimated_hours: f64,
) -> Result<TaskUpdateFieldsDto, BackendError> {
    if !estimated_hours.is_finite() || estimated_hours < 0.0 {
        return Err(invalid("La estimación de la tarea no es válida."));
    }
    Ok(TaskUpdateFieldsDto {
        end_date: Some(end_date.trim().to_string()),
        dynamic_end_date: Some(dynamic_end_date),
        estimated_hours: Some(estimated_hours),
        ..TaskUpdateFieldsDto::default()
    })
}

fn update(ticket_id: &str, fields: TaskUpdateFieldsDto) -> TaskMutationDto {
    TaskMutationDto::UpdateTicket {
        ticket_id: ticket_id.to_string(),
        fields,
    }
}

/// Resolves an intent against the snapshot the person was looking at. The
/// store still validates each mutation against its current revisions.
/// `new_id` supplies backend identifiers and `now_unix_ms` stamps comments.
pub fn resolve_board_intent(
    read: &TaskManagerSnapshotReadDto,
    intent: &TaskBoardIntent,
    new_id: &mut dyn FnMut() -> String,
    now_unix_ms: i64,
) -> Result<Vec<TaskMutationDto>, BackendError> {
    Ok(resolve_board_intent_outcome(read, intent, new_id, now_unix_ms, &BoardViewer::default())?.mutations)
}

/// Like [`resolve_board_intent`], with how to undo it and the task the
/// board highlights. `viewer` names the board's owner for its people.
pub fn resolve_board_intent_outcome(
    read: &TaskManagerSnapshotReadDto,
    intent: &TaskBoardIntent,
    new_id: &mut dyn FnMut() -> String,
    now_unix_ms: i64,
    viewer: &BoardViewer,
) -> Result<BoardIntentOutcome, BackendError> {
    let resolver = BoardResolver { read };
    if let Some(outcome) = resolve_board_actions(&resolver, intent, new_id, now_unix_ms, viewer) {
        return outcome;
    }
    let mutations = resolve_basic_intent(BoardResolver { read }, intent, new_id, now_unix_ms)?;
    let focus_ticket_id = mutations.iter().find_map(|mutation| match mutation {
        TaskMutationDto::CreateTicket { ticket_id, .. } => Some(ticket_id.clone()),
        _ => None,
    });
    Ok(BoardIntentOutcome { mutations, undo: None, focus_ticket_id })
}

fn resolve_basic_intent(
    resolver: BoardResolver<'_>,
    intent: &TaskBoardIntent,
    new_id: &mut dyn FnMut() -> String,
    now_unix_ms: i64,
) -> Result<Vec<TaskMutationDto>, BackendError> {
    let mutations = match intent {
        TaskBoardIntent::CreateTask {
            board,
            title,
            detail,
            priority,
            state,
            parent_path,
            end_date,
            dynamic_end_date,
            estimated_hours,
            project,
            assignees,
            workflow_id,
        } => {
            let library = resolver.library();
            let parent = match parent_path.trim() {
                "" => None,
                path => Some(resolver.ticket(path)?),
            };
            let board = resolver.board(parent.map_or(board.as_str(), |parent| parent.summary.board_id.as_str()))?;
            let priority = priority.unwrap_or(TaskPriority::Medium);
            let mut fields = schedule_fields(end_date, *dynamic_end_date, *estimated_hours)?;
            fields.project = Some(project.clone());
            fields.assignees = Some(assignees.clone());
            fields.context = Some(
                board
                    .context
                    .clone()
                    .unwrap_or_else(|| DEFAULT_CONTEXT_TAG.to_string()),
            );
            match state {
                TaskState::InProgress => fields.started_at_unix_ms = Some(Some(now_unix_ms)),
                state if state.is_archived() => fields.closed_at_unix_ms = Some(Some(now_unix_ms)),
                _ => {}
            }
            if !workflow_id.trim().is_empty() {
                let workflow = library
                    .config
                    .workflows
                    .iter()
                    .find(|workflow| workflow.id == workflow_id.trim())
                    .ok_or_else(|| not_found("Ese workflow no existe."))?;
                fields.workflow = Some(Some(TaskWorkflowStateDto::start(workflow)));
            }
            let parent_id = parent.map(|parent| parent.summary.ticket_id.as_str());
            let listed = siblings(library, &board.board_id, parent_id, "");
            // What is being done and what is urgent goes first.
            let first = parent.is_none() && (*state == TaskState::InProgress || priority >= TaskPriority::Urgent);
            let (order, moved) = if first { order_at(&listed, 0) } else { (bottom_order(&listed), Vec::new()) };
            fields.order = Some(order);
            let mut mutations = Vec::new();
            if !moved.is_empty() {
                mutations.push(TaskMutationDto::ArrangeTickets { orders: moved });
            }
            mutations.push(TaskMutationDto::CreateTicket {
                board_id: board.board_id.clone(),
                ticket_id: new_id(),
                title: title.trim().to_string(),
                content: detail.clone(),
                state: *state,
                priority,
                parent_ticket_id: parent_id.map(str::to_string),
                tags: Vec::new(),
                initial_fields: Some(fields),
            });
            mutations
        }
        TaskBoardIntent::ChangePriority {
            task_path,
            priority,
        } => vec![TaskMutationDto::ChangePriority {
            ticket_id: resolver.ticket(task_path)?.summary.ticket_id.clone(),
            priority: *priority,
        }],
        TaskBoardIntent::DeleteTask { task_path } => vec![TaskMutationDto::DeleteTicket {
            ticket_id: resolver.ticket(task_path)?.summary.ticket_id.clone(),
        }],
        TaskBoardIntent::AddComment { task_path, comment } => {
            let body = comment.trim();
            if body.is_empty() {
                return Ok(Vec::new());
            }
            vec![TaskMutationDto::AddComment {
                ticket_id: resolver.ticket(task_path)?.summary.ticket_id.clone(),
                comment_id: new_id(),
                body: body.to_string(),
                created_at_unix_ms: now_unix_ms,
            }]
        }
        TaskBoardIntent::CreateBoard {
            name,
            color,
            activity_hours_per_day,
            contexto,
            plan,
        } => {
            let name = sanitize_board_name(name);
            if name.is_empty() {
                return Err(invalid("El tablero necesita un nombre válido."));
            }
            if resolver.board_named(&name).is_some() {
                return Err(conflict(format!("Ya existe un tablero llamado \"{name}\".")));
            }
            let boards = &resolver.library().boards;
            vec![TaskMutationDto::CreateBoard {
                board_id: new_board_id(&name, |id| boards.iter().any(|board| board.board_id == id)),
                name,
                color: board_color(color),
                context: Some(
                    normalize_context_tag(contexto)
                        .unwrap_or_else(|| DEFAULT_CONTEXT_TAG.to_string()),
                ),
                activity_hours_per_day: Some(plan_activity_hours(plan.as_ref(), *activity_hours_per_day)),
                plan: plan.clone(),
            }]
        }
        TaskBoardIntent::UpdateBoard {
            previous_name,
            name,
            color,
            activity_hours_per_day,
            contexto,
            plan,
        } => {
            let board = resolver.board(previous_name)?;
            let requested_name = sanitize_board_name(name);
            if requested_name.is_empty() {
                return Err(invalid("El tablero necesita un nombre válido."));
            }
            // The default board keeps its name and color.
            let is_default = board.name == DEFAULT_BOARD_NAME;
            let next_name = if is_default {
                board.name.clone()
            } else {
                requested_name
            };
            let next_color = if is_default {
                board.color.clone()
            } else {
                board_color(color)
            };
            if resolver.board_named(&next_name).is_some_and(|other| other.board_id != board.board_id) {
                return Err(conflict(format!(
                    "Ya existe un tablero llamado \"{next_name}\"."
                )));
            }
            vec![TaskMutationDto::UpdateBoard {
                board_id: board.board_id.clone(),
                name: (next_name != board.name).then_some(next_name),
                color: (next_color != board.color).then_some(next_color),
                context: Some(
                    normalize_context_tag(contexto)
                        .unwrap_or_else(|| DEFAULT_CONTEXT_TAG.to_string()),
                ),
                activity_hours_per_day: Some(plan_activity_hours(plan.as_ref(), *activity_hours_per_day)),
                plan: plan.clone(),
            }]
        }
        TaskBoardIntent::DeleteBoard { name } => {
            let board = resolver.board(name)?;
            if board.name == DEFAULT_BOARD_NAME {
                return Err(invalid("El tablero principal no se puede eliminar."));
            }
            vec![TaskMutationDto::DeleteBoard {
                board_id: board.board_id.clone(),
            }]
        }
        TaskBoardIntent::Undo { .. } => {
            return Err(invalid("Deshacer lo resuelve el adaptador de Task Manager."));
        }
        // Card and board actions resolve in `task_board_actions`.
        _ => Vec::new(),
    };
    Ok(mutations)
}

/// Activity hours of a board: its workday when it has one.
fn plan_activity_hours(plan: Option<&TaskBoardPlanDto>, activity_hours_per_day: f64) -> f64 {
    plan.map(TaskBoardPlanDto::hours_per_day)
        .unwrap_or_else(|| normalize_activity_hours(activity_hours_per_day))
}

// ---------------------------------------------------------------------------
// Pomodoro
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PomodoroPhase {
    Work,
    ShortBreak,
    LongBreak,
}

impl PomodoroPhase {
    fn label(self) -> &'static str {
        match self {
            Self::Work => "Trabajo",
            Self::ShortBreak => "Descanso corto",
            Self::LongBreak => "Descanso largo",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PomodoroDurationsDto {
    pub work_minutes: f64,
    pub short_break_minutes: f64,
    pub long_break_minutes: f64,
    /// Work phases before a long break.
    #[serde(default = "default_pomodoro_cycles")]
    pub cycles: u32,
}

fn default_pomodoro_cycles() -> u32 {
    crate::pomodoro::WORK_CYCLES_BEFORE_LONG_BREAK
}

impl PomodoroDurationsDto {
    fn validate(&self) -> Result<(), BackendError> {
        let valid = |value: f64| value.is_finite() && (0.0..=24.0 * 60.0).contains(&value);
        if valid(self.work_minutes) && valid(self.short_break_minutes) && valid(self.long_break_minutes) {
            Ok(())
        } else {
            Err(invalid("La duración del pomodoro no es válida."))
        }
    }

    fn minutes(&self, phase: PomodoroPhase) -> f64 {
        match phase {
            PomodoroPhase::Work => self.work_minutes,
            PomodoroPhase::ShortBreak => self.short_break_minutes,
            PomodoroPhase::LongBreak => self.long_break_minutes,
        }
    }

    fn choice(&self) -> String {
        format!(
            "{}/{}/{}",
            self.work_minutes, self.short_break_minutes, self.long_break_minutes
        )
    }
}

/// What the Pomodoro timer reports. The timer itself runs in the device;
/// the backend decides what is logged and what the task accumulates.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum PomodoroEvent {
    /// One or more phases ran to completion; the accumulated deviation of
    /// the phase is charged to the last one.
    PhasesCompleted {
        phases: Vec<PomodoroPhase>,
        deviation_seconds: f64,
    },
    /// The person reset the timer in the middle of a phase or a deviation.
    Reset {
        phase: PomodoroPhase,
        elapsed_seconds: f64,
        deviation_seconds: f64,
        in_deviation: bool,
    },
    /// The person came back from a deviation; `completed_work` when the
    /// work phase finished while away.
    DeviationEnded {
        elapsed_seconds: f64,
        completed_work: bool,
    },
}

/// Log rows and task hours produced by a Pomodoro event.
#[derive(Debug, Clone, PartialEq)]
pub struct PomodoroRecordPlan {
    pub entries: Vec<PomodoroEntryInput>,
    pub worked_hours: f64,
    pub deviation_hours: f64,
}

fn seconds(value: f64) -> Result<f64, BackendError> {
    if value.is_finite() && (0.0..=7.0 * 24.0 * 3600.0).contains(&value) {
        Ok(value)
    } else {
        Err(invalid("El tiempo del pomodoro no es válido."))
    }
}

pub fn plan_pomodoro_record(
    event: &PomodoroEvent,
    durations: &PomodoroDurationsDto,
    task_title: Option<&str>,
) -> Result<PomodoroRecordPlan, BackendError> {
    durations.validate()?;
    let task = task_title.unwrap_or("-").to_string();
    let entry = |kind: &str, duration_minutes: f64, deviation_hours: f64, finalized: bool| {
        PomodoroEntryInput {
            kind: kind.to_string(),
            duration_choice: durations.choice(),
            task: task.clone(),
            duration_minutes,
            deviation_hours,
            finalized,
        }
    };
    let plan = match event {
        PomodoroEvent::PhasesCompleted {
            phases,
            deviation_seconds,
        } => {
            let deviation_hours = round_hours(seconds(*deviation_seconds)? / 3600.0);
            let last = phases.len().saturating_sub(1);
            let entries = phases
                .iter()
                .enumerate()
                .map(|(index, phase)| {
                    entry(
                        phase.label(),
                        durations.minutes(*phase),
                        if index == last { deviation_hours } else { 0.0 },
                        true,
                    )
                })
                .collect();
            let work_cycles = phases
                .iter()
                .filter(|phase| **phase == PomodoroPhase::Work)
                .count() as f64;
            PomodoroRecordPlan {
                entries,
                worked_hours: round_hours(work_cycles * durations.work_minutes / 60.0),
                deviation_hours,
            }
        }
        PomodoroEvent::Reset {
            phase,
            elapsed_seconds,
            deviation_seconds,
            in_deviation,
        } => {
            let elapsed = seconds(*elapsed_seconds)?;
            let deviation_seconds = seconds(*deviation_seconds)?
                + if *in_deviation { elapsed } else { 0.0 };
            let deviation_hours = round_hours(deviation_seconds / 3600.0);
            if elapsed <= 0.0 && deviation_hours <= 0.0 {
                return Ok(PomodoroRecordPlan {
                    entries: Vec::new(),
                    worked_hours: 0.0,
                    deviation_hours: 0.0,
                });
            }
            let worked_hours = if *phase == PomodoroPhase::Work && !*in_deviation {
                round_hours(elapsed / 3600.0)
            } else {
                0.0
            };
            PomodoroRecordPlan {
                entries: vec![entry(
                    phase.label(),
                    round_hours(elapsed / 60.0),
                    deviation_hours,
                    false,
                )],
                worked_hours,
                deviation_hours,
            }
        }
        PomodoroEvent::DeviationEnded {
            elapsed_seconds,
            completed_work,
        } => {
            let elapsed = seconds(*elapsed_seconds)?;
            let deviation_hours = round_hours(elapsed / 3600.0);
            if *completed_work {
                PomodoroRecordPlan {
                    entries: vec![entry(
                        PomodoroPhase::Work.label(),
                        durations.work_minutes,
                        deviation_hours,
                        true,
                    )],
                    worked_hours: round_hours(durations.work_minutes / 60.0),
                    deviation_hours,
                }
            } else {
                PomodoroRecordPlan {
                    entries: vec![entry(
                        "Desvío parcial",
                        round_hours(elapsed / 60.0),
                        deviation_hours,
                        false,
                    )],
                    worked_hours: 0.0,
                    deviation_hours,
                }
            }
        }
    };
    Ok(plan)
}

/// Adds the planned hours to the ticket's current totals.
pub fn pomodoro_hours_update(
    ticket: &TaskTicketDto,
    plan: &PomodoroRecordPlan,
) -> Option<TaskMutationDto> {
    if plan.worked_hours <= 0.0 && plan.deviation_hours <= 0.0 {
        return None;
    }
    let mut fields = TaskUpdateFieldsDto::default();
    if plan.worked_hours > 0.0 {
        fields.dedicated_hours = Some(round_hours(ticket.dedicated_hours + plan.worked_hours));
    }
    if plan.deviation_hours > 0.0 {
        fields.deviation_hours = Some(round_hours(ticket.deviation_hours + plan.deviation_hours));
    }
    Some(update(&ticket.summary.ticket_id, fields))
}

/// Ticket of a Pomodoro selection, if it still exists.
pub fn pomodoro_ticket<'a>(
    read: &'a TaskManagerSnapshotReadDto,
    task_path: Option<&str>,
) -> Option<&'a TaskTicketDto> {
    let task_path = task_path.map(str::trim).filter(|path| !path.is_empty())?;
    BoardResolver { read }.ticket(task_path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_manager_tools::{
        TaskDocumentRouteDto, TaskManagerConfigDto, TaskManagerContextDto,
        TaskTicketSummaryDto, TASK_MANAGER_SNAPSHOT_READ_VERSION,
    };

    fn ticket(id: &str, title: &str, path: &str, board: &str) -> TaskTicketDto {
        TaskTicketDto {
            summary: TaskTicketSummaryDto {
                library_id: "lib".into(),
                ticket_id: id.into(),
                board_id: board.into(),
                title: title.into(),
                state: TaskState::Pending,
                priority: TaskPriority::Medium,
                parent_ticket_id: None,
                detail_preview: String::new(),
                revision: 1,
                logical_path: path.into(),
            },
            content: String::new(),
            tags: Vec::new(),
            dependencies: Vec::new(),
            checklist: Vec::new(),
            start_date: String::new(),
            end_date: String::new(),
            dynamic_end_date: true,
            dedicated_hours: 1.5,
            estimated_hours: 0.0,
            deviation_hours: 0.25,
            order: 10.0,
            context: None,
            related_documents: Vec::new(),
            related_tasks: Vec::new(),
            project: None,
            assignees: Vec::new(),
            started_at_unix_ms: None,
            closed_at_unix_ms: None,
            block_note: None,
            workflow: None,
        }
    }

    fn board(id: &str, context: Option<&str>) -> TaskBoardDto {
        TaskBoardDto {
            library_id: "lib".into(),
            board_id: id.into(),
            name: id.into(),
            color: "#123456".into(),
            context: context.map(str::to_string),
            revision: 1,
            order: 0,
        }
    }

    fn read() -> TaskManagerSnapshotReadDto {
        let mut child = ticket("t2", "Hija", "task-mannager/work/subTasks/Hija.md", "work");
        child.summary.parent_ticket_id = Some("t1".into());
        let mut done = ticket("t3", "Hecha", "task-mannager/finished/Hecha.md", "work");
        done.summary.state = TaskState::Completed;
        TaskManagerSnapshotReadDto {
            version: TASK_MANAGER_SNAPSHOT_READ_VERSION,
            context: TaskManagerContextDto {
                library_id: "lib".into(),
                library_user_id: "user-owner".into(),
                active_board_id: None,
                allowed_board_ids: Vec::new(),
            },
            snapshot: TaskManagerLibrarySnapshotDto {
                library_id: "lib".into(),
                users: Vec::new(),
                boards: vec![board("work", Some("#Laboral")), board("default", None)],
                tickets: vec![
                    ticket("t1", "Madre", "task-mannager/work/Madre.md", "work"),
                    child,
                    done,
                ],
                comments: Vec::new(),
                generation: 7,
                config: TaskManagerConfigDto {
                    activity_hours_per_day: BTreeMap::from([("work".to_string(), 6.0)]),
                    ..TaskManagerConfigDto::default()
                },
            },
            routes: vec![TaskDocumentRouteDto {
                entity_type: "ticket".into(),
                entity_id: "t1".into(),
                logical_path: "task-mannager/work/Madre.md".into(),
            }],
            revisions: Vec::new(),
        }
    }

    fn resolve(intent: TaskBoardIntent) -> Result<Vec<TaskMutationDto>, BackendError> {
        resolve_in(&read(), intent)
    }

    fn resolve_in(read: &TaskManagerSnapshotReadDto, intent: TaskBoardIntent) -> Result<Vec<TaskMutationDto>, BackendError> {
        let mut counter = 0;
        resolve_board_intent(
            read,
            &intent,
            &mut || {
                counter += 1;
                format!("new-{counter}")
            },
            42,
        )
    }

    #[test]
    fn view_lists_boards_states_tasks_and_panels() {
        let mut read = read();
        read.snapshot.boards[1].order = 0;
        read.snapshot.boards[0].order = 1;
        let mut urgent = ticket("t4", "Antes", "task-mannager/work/Antes.md", "work");
        urgent.order = 5.0;
        read.snapshot.tickets.push(urgent);
        let view = project_board_view(&read.snapshot, Vec::new());
        assert_eq!(view.generation, 7);
        assert_eq!(view.boards.iter().map(|board| board.name.as_str()).collect::<Vec<_>>(), ["default", "work"]);
        assert_eq!(view.boards[0].contexto, DEFAULT_CONTEXT_TAG);
        assert_eq!(view.boards[1].activity_hours_per_day, 6.0);
        assert_eq!(
            view.columns.iter().map(|column| (column.key.as_str(), column.label.as_str())).collect::<Vec<_>>(),
            [
                ("pending", "Pendiente"),
                ("in-progress", "En progreso"),
                ("blocked", "Bloqueado"),
                ("completed", "Completado"),
                ("cancelled", "Cancelado"),
            ]
        );
        assert_eq!(
            view.lists[1],
            TaskBoardListDto {
                board: "work".into(),
                open_paths: vec!["task-mannager/work/Antes.md".into(), "task-mannager/work/Madre.md".into()],
                closed_paths: vec!["task-mannager/finished/Hecha.md".into()],
            }
        );
        let parent = view.tasks.iter().find(|task| task.id == "t1").unwrap();
        assert_eq!(parent.subtask_paths, ["task-mannager/work/subTasks/Hija.md"]);
        assert_eq!((parent.subtask_done, parent.subtask_total), (0, 1));
        let child = view.tasks.iter().find(|task| task.id == "t2").unwrap();
        assert_eq!(child.parent_path.as_deref(), Some("task-mannager/work/Madre.md"));
        assert_eq!(child.file_name, "Hija");
        assert_eq!(view.panel_paths[FINISHED_PANEL_ID], vec!["task-mannager/finished/Hecha.md"]);
        assert_eq!(view.panel_paths["work"].len(), 3);
        assert_eq!(view.panel_paths[TABLE_PANEL_ID].len(), 3);
        assert_eq!(view.archive.finished[0].board, "work");
        assert_eq!(view.archive.finished[0].board_color.as_deref(), Some("#123456"));
    }

    fn new_task(title: &str, state: TaskState, priority: Option<TaskPriority>, parent_path: &str) -> TaskBoardIntent {
        TaskBoardIntent::CreateTask {
            board: "WORK".into(),
            title: title.into(),
            detail: "detalle".into(),
            priority,
            state,
            parent_path: parent_path.into(),
            end_date: "2026-10-01".into(),
            dynamic_end_date: false,
            estimated_hours: 3.0,
            project: " Remesas ".into(),
            assignees: vec!["Ana".into(), " ana ".into(), "Luis".into()],
            workflow_id: String::new(),
        }
    }

    #[test]
    fn create_task_resolves_board_parent_and_board_context() {
        let mutations = resolve(new_task(" Nueva ", TaskState::Pending, None, "task-mannager/work/Madre.md")).unwrap();
        let [TaskMutationDto::CreateTicket { board_id, ticket_id, title, priority, parent_ticket_id, initial_fields, .. }] =
            mutations.as_slice()
        else {
            panic!("create ticket expected");
        };
        assert_eq!((board_id.as_str(), ticket_id.as_str(), title.as_str()), ("work", "new-1", "Nueva"));
        assert_eq!(*priority, TaskPriority::Medium);
        assert_eq!(parent_ticket_id.as_deref(), Some("t1"));
        let fields = initial_fields.as_ref().unwrap();
        assert_eq!(fields.context.as_deref(), Some("#Laboral"));
        assert_eq!(fields.dynamic_end_date, Some(false));
        assert_eq!(fields.project.as_deref(), Some(" Remesas "));
        assert_eq!(fields.assignees.as_ref().map(Vec::len), Some(3));
        assert_eq!(fields.order, Some(20.0), "after its sibling");
    }

    #[test]
    fn a_new_task_goes_last_and_an_urgent_or_running_one_first() {
        let order = |state, priority| {
            let mutations = resolve(new_task("Nueva", state, priority, "")).unwrap();
            let [TaskMutationDto::CreateTicket { initial_fields: Some(fields), .. }] = mutations.as_slice() else {
                panic!("create ticket expected");
            };
            (fields.order, fields.started_at_unix_ms)
        };
        assert_eq!(order(TaskState::Pending, None), (Some(20.0), None));
        assert_eq!(order(TaskState::Pending, Some(TaskPriority::Urgent)), (Some(5.0), None));
        assert_eq!(order(TaskState::InProgress, None), (Some(5.0), Some(Some(42))));
    }

    #[test]
    fn unknown_boards_workflows_and_paths_are_rejected() {
        let mut task = new_task("x", TaskState::Pending, None, "");
        let TaskBoardIntent::CreateTask { workflow_id, .. } = &mut task else { unreachable!() };
        *workflow_id = "no existe".into();
        assert_eq!(resolve(task).unwrap_err().code, BackendErrorCode::NotFound);
        let error = resolve(TaskBoardIntent::DeleteTask {
            task_path: "missing.md".into(),
        })
        .unwrap_err();
        assert_eq!(error.code, BackendErrorCode::NotFound);
    }

    #[test]
    fn boards_are_sanitized_unique_and_the_default_keeps_its_identity() {
        let mutations = resolve(TaskBoardIntent::CreateBoard {
            name: " Mi/Tablero ".into(),
            color: String::new(),
            activity_hours_per_day: 30.0,
            contexto: "Laboral".into(),
            plan: None,
        })
        .unwrap();
        assert_eq!(
            mutations[0],
            TaskMutationDto::CreateBoard {
                board_id: "mi-tablero".into(),
                name: "Mi-Tablero".into(),
                color: DEFAULT_BOARD_COLOR.into(),
                context: Some("#Laboral".into()),
                activity_hours_per_day: Some(24.0),
                plan: None,
            }
        );
        assert_eq!(
            resolve(TaskBoardIntent::CreateBoard {
                name: "Work".into(),
                color: String::new(),
                activity_hours_per_day: 8.0,
                contexto: String::new(),
                plan: None,
            })
            .unwrap_err()
            .code,
            BackendErrorCode::Conflict
        );
        // The same board may change only its case.
        let mutations = resolve(TaskBoardIntent::UpdateBoard {
            previous_name: "work".into(),
            name: "Work".into(),
            color: "#000000".into(),
            activity_hours_per_day: 8.0,
            contexto: String::new(),
            plan: None,
        })
        .unwrap();
        assert!(matches!(&mutations[0], TaskMutationDto::UpdateBoard { name: Some(name), .. } if name == "Work"));
        assert_eq!(new_board_id("Casa", |id| id == "casa" || id == "casa-2"), "casa-3");
        let mutations = resolve(TaskBoardIntent::UpdateBoard {
            previous_name: "default".into(),
            name: "otro".into(),
            color: "#000000".into(),
            activity_hours_per_day: 8.0,
            contexto: String::new(),
            plan: None,
        })
        .unwrap();
        let TaskMutationDto::UpdateBoard { name, color, .. } = &mutations[0] else {
            panic!("update board expected");
        };
        assert!(name.is_none() && color.is_none());
        assert!(resolve(TaskBoardIntent::DeleteBoard {
            name: "default".into()
        })
        .is_err());
    }

    #[test]
    fn pomodoro_plans_log_rows_and_task_hours() {
        let durations = PomodoroDurationsDto {
            work_minutes: 25.0,
            short_break_minutes: 5.0,
            long_break_minutes: 15.0,
            cycles: 4,
        };
        let plan = plan_pomodoro_record(
            &PomodoroEvent::PhasesCompleted {
                phases: vec![PomodoroPhase::Work, PomodoroPhase::ShortBreak],
                deviation_seconds: 900.0,
            },
            &durations,
            Some("Madre"),
        )
        .unwrap();
        assert_eq!(plan.entries.len(), 2);
        assert_eq!(plan.entries[0].kind, "Trabajo");
        assert_eq!(plan.entries[0].deviation_hours, 0.0);
        assert_eq!(plan.entries[1].deviation_hours, 0.25);
        assert_eq!(plan.entries[0].duration_choice, "25/5/15");
        assert_eq!(plan.worked_hours, 0.42);
        let read = read();
        let ticket = pomodoro_ticket(&read, Some("task-mannager/work/Madre.md")).unwrap();
        let Some(TaskMutationDto::UpdateTicket { fields, .. }) = pomodoro_hours_update(ticket, &plan)
        else {
            panic!("hours update expected");
        };
        assert_eq!(fields.dedicated_hours, Some(1.92));
        assert_eq!(fields.deviation_hours, Some(0.5));

        let reset = plan_pomodoro_record(
            &PomodoroEvent::Reset {
                phase: PomodoroPhase::Work,
                elapsed_seconds: 0.0,
                deviation_seconds: 0.0,
                in_deviation: false,
            },
            &durations,
            None,
        )
        .unwrap();
        assert!(reset.entries.is_empty());
        let partial = plan_pomodoro_record(
            &PomodoroEvent::DeviationEnded {
                elapsed_seconds: 600.0,
                completed_work: false,
            },
            &durations,
            None,
        )
        .unwrap();
        assert_eq!(partial.entries[0].kind, "Desvío parcial");
        assert_eq!(partial.entries[0].task, "-");
        assert_eq!(partial.worked_hours, 0.0);
    }
}
