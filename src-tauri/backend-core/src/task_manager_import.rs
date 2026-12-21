//! Brings to the Task Manager the tasks of the Obsidian plugin
//! «Tareas Manager»: one note per task in `Tareas/`, with its data in the
//! frontmatter, and the teams and workflow templates in the plugin's
//! `data.json`. A team becomes a board. The notes are only read.
//!
//! Importing twice brings only what is new: each task keeps an id that comes
//! from its note.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::error::BackendError;
use crate::task_board_plan::{fold, BOARD_PALETTE};
use crate::task_manager_tools::{
    markdown_preview, TaskBoardDto, TaskManagerLibrarySnapshotDto, TaskMutationDto, TaskPriority, TaskState, TaskTicketDto,
    TaskTicketSummaryDto, MAX_TASK_HOURS, MAX_TASK_TEXT_CHARS, MAX_TASK_TITLE_CHARS,
};
use crate::task_manager_ui::{new_board_id, round_hours, sanitize_board_name, DEFAULT_BOARD_NAME, DEFAULT_CONTEXT_TAG};
use crate::task_workflow::{
    TaskWorkflowAction, TaskWorkflowDto, TaskWorkflowEventDto, TaskWorkflowStateDto, MAX_WORKFLOW_HISTORY,
};

/// Folder of the vault where the plugin keeps its tasks.
pub const IMPORT_FOLDER: &str = "Tareas";
/// Teams and workflow templates of the plugin, from the vault's root.
pub const IMPORT_SETTINGS_PATH: &str = ".obsidian/plugins/tareas-manager/data.json";
/// Most notes one import reads.
pub const MAX_IMPORT_NOTES: usize = 5_000;
const MAX_SKIPPED_ROWS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportNote {
    /// Path inside `Tareas/`, with `/`.
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportSource {
    pub notes: Vec<ImportNote>,
    /// Text of the plugin's `data.json`; none when it was not found.
    pub settings: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskImportBoardDto {
    pub name: String,
    pub color: String,
    pub is_new: bool,
    /// Tasks and subtasks it receives.
    pub tasks: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskImportWorkflowDto {
    pub name: String,
    pub is_new: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskImportSkippedDto {
    pub name: String,
    pub reason: String,
}

/// What an import would bring, for the person to confirm.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskImportPreviewDto {
    /// «24 tareas y 8 subtareas nuevas», or why there is nothing to bring.
    pub summary: String,
    pub can_import: bool,
    pub boards: Vec<TaskImportBoardDto>,
    pub workflows: Vec<TaskImportWorkflowDto>,
    /// Notes left out, the first ones.
    pub skipped: Vec<TaskImportSkippedDto>,
    pub skipped_total: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskImportPlan {
    pub preview: TaskImportPreviewDto,
    /// None when there is nothing new.
    pub mutation: Option<TaskMutationDto>,
}

/// A note of the plugin, read.
struct ImportedTask {
    ticket_id: String,
    basename: String,
    title: String,
    content: String,
    state: TaskState,
    priority: TaskPriority,
    team: String,
    parent: String,
    dedicated: f64,
    estimated: f64,
    order: f64,
    workflow: Option<TaskWorkflowStateDto>,
}

fn clean(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn count(number: usize, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

/// `[[Folder/Note#x|y]]` or `Note.md` → `Note`.
fn note_name(reference: &str) -> String {
    let name = reference.trim().trim_start_matches("[[").trim_end_matches("]]");
    let name = name.split(['|', '#']).next().unwrap_or_default();
    let name = name.rsplit('/').next().unwrap_or_default().trim();
    name.strip_suffix(".md").unwrap_or(name).trim().to_string()
}

fn ticket_id(path: &str) -> String {
    let digest = Sha256::digest(format!("tareas-manager:{path}").as_bytes());
    format!("obsidian-{}", digest.iter().take(12).map(|byte| format!("{byte:02x}")).collect::<String>())
}

/// Frontmatter and body of a note; none without a closed frontmatter.
fn split_note(content: &str) -> Option<(String, String)> {
    let content = content.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let rest = content.strip_prefix("---\n")?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Some((rest[..offset].to_string(), rest[offset + line.len()..].to_string()));
        }
        offset += line.len();
    }
    None
}

fn text(fields: &Map<String, Value>, key: &str) -> String {
    match fields.get(key) {
        Some(Value::String(value)) => value.trim().to_string(),
        Some(Value::Number(value)) => value.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        _ => String::new(),
    }
}

fn number(fields: &Map<String, Value>, key: &str) -> Option<f64> {
    match fields.get(key) {
        Some(Value::Number(value)) => value.as_f64(),
        Some(Value::String(value)) => value.trim().replace(',', ".").parse().ok(),
        _ => None,
    }
    .filter(|value| value.is_finite())
}

fn hours(fields: &Map<String, Value>, key: &str) -> f64 {
    round_hours(number(fields, key).unwrap_or(0.0).clamp(0.0, MAX_TASK_HOURS))
}

fn priority(name: &str) -> TaskPriority {
    match fold(name).as_str() {
        "baja" => TaskPriority::Low,
        "alta" => TaskPriority::High,
        "urgente" => TaskPriority::Urgent,
        _ => TaskPriority::Medium,
    }
}

/// `workflow`, `workflow_current` and `workflow_history` of a note.
fn workflow_state(fields: &Map<String, Value>) -> Option<TaskWorkflowStateDto> {
    let workflow_id = Some(text(fields, "workflow")).filter(|id| !id.is_empty())?;
    let events = fields.get("workflow_history").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let history = events
        .iter()
        .skip(events.len().saturating_sub(MAX_WORKFLOW_HISTORY))
        .filter_map(|event| {
            let event = event.as_object()?;
            Some(TaskWorkflowEventDto {
                node: text(event, "node"),
                action: TaskWorkflowAction::from_key(&text(event, "action"))?,
                branch: Some(clean(&text(event, "branch"))).filter(|branch| !branch.is_empty()),
                at_unix_ms: text(event, "ts").parse::<jiff::Timestamp>().map(|at| at.as_millisecond()).unwrap_or(0),
            })
        })
        .collect();
    let current = Some(text(fields, "workflow_current")).filter(|node| !node.is_empty());
    Some(TaskWorkflowStateDto { workflow_id, current, history }).filter(|state| state.validate().is_ok())
}

/// The text of the task: the body without the title the plugin repeats as a
/// heading, after the `detalle` when the body does not have it.
fn ticket_content(title: &str, detail: &str, body: &str) -> String {
    let body = body.trim();
    let mut lines = body.splitn(2, '\n');
    let first = lines.next().unwrap_or_default();
    let body = match first.strip_prefix("# ") {
        Some(heading) if clean(heading) == title => lines.next().unwrap_or_default().trim(),
        _ => body,
    };
    if detail.is_empty() || clean(body).contains(&clean(detail)) {
        body.to_string()
    } else if body.is_empty() {
        detail.to_string()
    } else {
        format!("{detail}\n\n{body}")
    }
}

fn read_note(note: &ImportNote) -> Result<ImportedTask, String> {
    let basename = note_name(&note.path);
    let (frontmatter, body) = split_note(&note.content).ok_or("No tiene propiedades de tarea.")?;
    let fields = serde_yaml_ng::from_str::<Map<String, Value>>(&frontmatter)
        .map_err(|_| "Sus propiedades no se pudieron leer.")?;
    let mut title = Some(clean(&text(&fields, "tarea"))).filter(|title| !title.is_empty()).unwrap_or_else(|| clean(&basename));
    let content = ticket_content(&title, &text(&fields, "detalle"), &body);
    if title.chars().count() > MAX_TASK_TITLE_CHARS {
        title = format!("{}…", title.chars().take(MAX_TASK_TITLE_CHARS - 1).collect::<String>());
    }
    if content.chars().count() > MAX_TASK_TEXT_CHARS {
        return Err(format!("Supera los {MAX_TASK_TEXT_CHARS} caracteres que admite una tarea."));
    }
    Ok(ImportedTask {
        ticket_id: ticket_id(&note.path),
        title,
        content,
        state: TaskState::from_name(&text(&fields, "estado")).unwrap_or(TaskState::Pending),
        priority: priority(&text(&fields, "prioridad")),
        team: text(&fields, "equipo"),
        parent: note_name(&text(&fields, "parent")),
        dedicated: hours(&fields, "dedicado"),
        estimated: hours(&fields, "estimacion"),
        order: number(&fields, "order").unwrap_or(f64::MAX),
        workflow: workflow_state(&fields),
        basename,
    })
}

/// Hue in degrees, none for a grey.
fn hue(color: &str) -> Option<f64> {
    let hex = color.trim().strip_prefix('#')?;
    let hex = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect::<String>() } else { hex.to_string() };
    let channel = |index: usize| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok().map(f64::from);
    let (red, green, blue) = (channel(0)?, channel(2)?, channel(4)?);
    let (most, least) = (red.max(green).max(blue), red.min(green).min(blue));
    let spread = most - least;
    if spread < 32.0 {
        return None;
    }
    let sector = if most == red {
        ((green - blue) / spread).rem_euclid(6.0)
    } else if most == green {
        (blue - red) / spread + 2.0
    } else {
        (red - green) / spread + 4.0
    };
    Some(sector * 60.0)
}

/// The board color closest to a color of the plugin; slate for a grey.
fn board_color(color: &str) -> String {
    const SLATE: usize = 7;
    let Some(wanted) = hue(color) else {
        return BOARD_PALETTE[SLATE].to_string();
    };
    let distance = |candidate: &str| {
        let gap = (hue(candidate).unwrap_or(wanted + 180.0) - wanted).abs();
        gap.min(360.0 - gap)
    };
    BOARD_PALETTE[..SLATE]
        .iter()
        .min_by(|left, right| distance(left).total_cmp(&distance(right)))
        .map_or_else(|| BOARD_PALETTE[SLATE].to_string(), |color| color.to_string())
}

/// Teams (name, color) and templates of the plugin's `data.json`.
fn read_settings(settings: Option<&str>, warnings: &mut Vec<String>) -> (Vec<(String, String)>, Vec<TaskWorkflowDto>) {
    let Some(settings) = settings else {
        warnings.push(
            "No se encontró la configuración del plugin: los tableros salen de las tareas y los workflows no se traen. Para traerlos, elegí la carpeta raíz de la bóveda."
                .to_string(),
        );
        return Default::default();
    };
    let Ok(settings) = serde_json::from_str::<Value>(settings.trim_start_matches('\u{feff}')) else {
        warnings.push("La configuración del plugin no se pudo leer: los tableros salen de las tareas y los workflows no se traen.".to_string());
        return Default::default();
    };
    let list = |key: &str| settings.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let teams = list("equipos")
        .iter()
        .filter_map(Value::as_object)
        .map(|team| (text(team, "name"), text(team, "color")))
        .filter(|(name, _)| !name.is_empty())
        .collect();
    let mut workflows = Vec::<TaskWorkflowDto>::new();
    for value in list("workflows") {
        let name = value.get("name").and_then(Value::as_str).unwrap_or("sin nombre").to_string();
        let workflow = serde_json::from_value::<TaskWorkflowDto>(value)
            .map_err(|_| "no tiene el formato esperado.".to_string())
            .map(|workflow| workflow.normalized([]))
            .and_then(|workflow| match workflow.problems().as_slice() {
                [] if workflows.iter().any(|known| known.id == workflow.id) => Err("su id está repetido.".to_string()),
                [] => Ok(workflow),
                problems => Err(problems.join(" ")),
            });
        match workflow {
            Ok(workflow) => workflows.push(workflow),
            Err(reason) => warnings.push(format!("El workflow «{name}» no se trae: {reason}")),
        }
    }
    (teams, workflows)
}

/// Boards an import uses: the ones the library has, by name, and new ones.
struct ImportBoards<'a> {
    snapshot: &'a TaskManagerLibrarySnapshotDto,
    created: Vec<TaskBoardDto>,
    by_team: HashMap<String, String>,
}

impl ImportBoards<'_> {
    /// Board of a team; a task without one goes to the main board.
    fn board_for(&mut self, team: &str, color: &str) -> String {
        let name = Some(sanitize_board_name(team)).filter(|name| !name.is_empty()).unwrap_or_else(|| DEFAULT_BOARD_NAME.to_string());
        let key = fold(&name);
        if let Some(board_id) = self.by_team.get(&key) {
            return board_id.clone();
        }
        let known = self.snapshot.boards.iter().find(|board| fold(&board.name) == key);
        let board_id = known.map(|board| board.board_id.clone()).unwrap_or_else(|| {
            let taken = |id: &str| self.snapshot.boards.iter().chain(&self.created).any(|board| board.board_id == id);
            let board_id = new_board_id(&name, taken);
            self.created.push(TaskBoardDto {
                library_id: self.snapshot.library_id.clone(),
                board_id: board_id.clone(),
                name,
                color: board_color(color),
                context: Some(DEFAULT_CONTEXT_TAG.to_string()),
                revision: 1,
                order: self.created.len() as u32,
            });
            board_id
        });
        self.by_team.insert(key, board_id.clone());
        board_id
    }

    fn get(&self, board_id: &str) -> Option<&TaskBoardDto> {
        self.snapshot.boards.iter().chain(&self.created).find(|board| board.board_id == board_id)
    }
}

/// Main task a subtask ends under: Notia has one level, so the subtask of a
/// subtask goes under the first task of its line.
fn main_task(index: usize, parents: &[Option<usize>]) -> Option<usize> {
    let mut seen = HashSet::from([index]);
    let mut current = parents[index]?;
    while seen.insert(current) {
        match parents[current] {
            Some(next) => current = next,
            None => return Some(current),
        }
    }
    None
}

/// What importing `source` into the library would do.
pub fn plan_import(source: &ImportSource, snapshot: &TaskManagerLibrarySnapshotDto) -> Result<TaskImportPlan, BackendError> {
    let mut warnings = Vec::new();
    let mut skipped = Vec::new();
    let mut tasks = Vec::new();
    for note in &source.notes {
        match read_note(note) {
            Ok(task) => tasks.push(task),
            Err(reason) => skipped.push(TaskImportSkippedDto { name: note.path.clone(), reason }),
        }
    }
    // The order the plugin shows them in.
    tasks.sort_by(|left, right| left.order.total_cmp(&right.order).then_with(|| left.basename.cmp(&right.basename)));

    let (teams, templates) = read_settings(source.settings.as_deref(), &mut warnings);
    let mut boards = ImportBoards { snapshot, created: Vec::new(), by_team: HashMap::new() };
    for (name, color) in &teams {
        boards.board_for(name, color);
    }

    let mut by_name = HashMap::new();
    for (index, task) in tasks.iter().enumerate() {
        by_name.entry(fold(&task.basename)).or_insert(index);
    }
    let parents = tasks
        .iter()
        .enumerate()
        .map(|(index, task)| {
            let parent = by_name.get(&fold(&task.parent)).copied().filter(|parent| *parent != index);
            parent.filter(|_| !task.parent.is_empty())
        })
        .collect::<Vec<_>>();
    let orphans = tasks.iter().zip(&parents).filter(|(task, parent)| !task.parent.is_empty() && parent.is_none()).count();
    if orphans > 0 {
        warnings.push(format!("{} sin su tarea principal: se traen como tareas principales.", count(orphans, "subtarea quedó", "subtareas quedaron")));
    }

    let known_tickets = snapshot.tickets.iter().map(|ticket| (ticket.summary.ticket_id.as_str(), ticket)).collect::<HashMap<_, _>>();
    let known_templates = &snapshot.config.workflows;
    let template = |id: &str| known_templates.iter().chain(&templates).find(|workflow| workflow.id == id);
    let mains = (0..tasks.len()).map(|index| main_task(index, &parents)).collect::<Vec<_>>();
    let mut last_order = BTreeMap::<(String, Option<String>), f64>::new();
    for ticket in &snapshot.tickets {
        let list = (ticket.summary.board_id.clone(), ticket.summary.parent_ticket_id.clone());
        let last = last_order.entry(list).or_insert(0.0);
        *last = last.max(ticket.order.min(1_000_000.0));
    }
    let (mut tickets, mut already, mut subtasks, mut without_template) = (Vec::new(), 0, 0, 0);
    for (index, task) in tasks.iter().enumerate() {
        if known_tickets.contains_key(task.ticket_id.as_str()) {
            already += 1;
            continue;
        }
        let main = mains[index].map(|main| &tasks[main]);
        // Its main task may have come in an earlier import, and moved since.
        let known_main = main.and_then(|main| known_tickets.get(main.ticket_id.as_str()));
        let parent_ticket_id = match known_main {
            Some(known) => Some(known.summary.parent_ticket_id.clone().unwrap_or_else(|| known.summary.ticket_id.clone())),
            None => main.map(|main| main.ticket_id.clone()),
        };
        let board_id = match known_main {
            Some(known) => known.summary.board_id.clone(),
            None => boards.board_for(&main.unwrap_or(task).team, ""),
        };
        let workflow = task.workflow.clone().map(|state| match template(&state.workflow_id) {
            Some(template) if state.current.is_none() && state.history.is_empty() => TaskWorkflowStateDto::start(template),
            _ => state,
        });
        if workflow.as_ref().is_some_and(|state| template(&state.workflow_id).is_none()) {
            without_template += 1;
        }
        subtasks += usize::from(parent_ticket_id.is_some());
        let last = last_order.entry((board_id.clone(), parent_ticket_id.clone())).or_insert(0.0);
        *last += 10.0;
        tickets.push(TaskTicketDto {
            summary: TaskTicketSummaryDto {
                library_id: snapshot.library_id.clone(),
                ticket_id: task.ticket_id.clone(),
                title: task.title.clone(),
                state: task.state,
                priority: task.priority,
                detail_preview: markdown_preview(&task.content),
                revision: 1,
                logical_path: String::new(),
                parent_ticket_id: parent_ticket_id.clone(),
                board_id: board_id.clone(),
            },
            content: task.content.clone(),
            tags: vec![if parent_ticket_id.is_some() { "sub-task" } else { "task" }.to_string()],
            dependencies: Vec::new(),
            checklist: Vec::new(),
            start_date: String::new(),
            end_date: String::new(),
            dynamic_end_date: true,
            dedicated_hours: task.dedicated,
            estimated_hours: task.estimated,
            deviation_hours: 0.0,
            order: *last,
            context: boards.get(&board_id).and_then(|board| board.context.clone()),
            related_documents: Vec::new(),
            related_tasks: Vec::new(),
            project: None,
            assignees: Vec::new(),
            started_at_unix_ms: None,
            closed_at_unix_ms: None,
            block_note: None,
            workflow,
        });
    }
    if without_template > 0 {
        warnings.push(format!(
            "{} un workflow que no se trae: podés quitarlo o elegir otro desde la tarea.",
            count(without_template, "tarea sigue", "tareas siguen")
        ));
    }
    let embeds = tickets.iter().filter(|ticket| ticket.content.contains("![[") || ticket.content.contains("](")).count();
    if embeds > 0 {
        warnings.push(format!(
            "{} imágenes, adjuntos o enlaces: el texto se trae igual, pero esos archivos no se copian.",
            count(embeds, "tarea tiene", "tareas tienen")
        ));
    }

    // A later import does not bring back an empty board renamed or deleted since.
    if already > 0 {
        boards.created.retain(|board| tickets.iter().any(|ticket| ticket.summary.board_id == board.board_id));
    }
    let new_templates = templates.iter().filter(|workflow| known_templates.iter().all(|known| known.id != workflow.id)).cloned().collect::<Vec<_>>();
    let mut received = BTreeMap::<&str, usize>::new();
    for ticket in &tickets {
        *received.entry(ticket.summary.board_id.as_str()).or_default() += 1;
    }
    let board_rows = snapshot
        .boards
        .iter()
        .filter(|board| received.contains_key(board.board_id.as_str()))
        .map(|board| (board, false))
        .chain(boards.created.iter().map(|board| (board, true)))
        .map(|(board, is_new)| TaskImportBoardDto {
            name: board.name.clone(),
            color: board.color.clone(),
            is_new,
            tasks: received.get(board.board_id.as_str()).copied().unwrap_or(0),
        })
        .collect::<Vec<_>>();
    let can_import = !tickets.is_empty() || !boards.created.is_empty() || !new_templates.is_empty();
    let main_tasks = tickets.len() - subtasks;
    let summary = if !can_import && already > 0 {
        "Ya está todo importado.".to_string()
    } else if !can_import {
        format!("No hay tareas del plugin en esta carpeta. Tiene que tener una carpeta «{IMPORT_FOLDER}».")
    } else {
        let mut summary = format!(
            "{} y {}",
            count(main_tasks, "tarea nueva", "tareas nuevas"),
            count(subtasks, "subtarea nueva", "subtareas nuevas")
        );
        if already > 0 {
            summary.push_str(&format!("; {}", count(already, "ya estaba importada", "ya estaban importadas")));
        }
        summary
    };
    let preview = TaskImportPreviewDto {
        summary,
        can_import,
        boards: board_rows,
        workflows: templates
            .iter()
            .map(|workflow| TaskImportWorkflowDto {
                name: workflow.name.clone(),
                is_new: new_templates.iter().any(|new| new.id == workflow.id),
            })
            .collect(),
        skipped_total: skipped.len(),
        skipped: skipped.into_iter().take(MAX_SKIPPED_ROWS).collect(),
        warnings,
    };
    let mutation = can_import.then(|| TaskMutationDto::Import { boards: boards.created, workflows: new_templates, tickets });
    Ok(TaskImportPlan { preview, mutation })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_manager_tools::TaskManagerConfigDto;

    fn library(boards: Vec<TaskBoardDto>, tickets: Vec<TaskTicketDto>, workflows: Vec<TaskWorkflowDto>) -> TaskManagerLibrarySnapshotDto {
        TaskManagerLibrarySnapshotDto {
            library_id: "library".into(),
            users: Vec::new(),
            boards,
            tickets,
            comments: Vec::new(),
            generation: 1,
            config: TaskManagerConfigDto { workflows, ..TaskManagerConfigDto::default() },
        }
    }

    fn note(path: &str, frontmatter: &str, body: &str) -> ImportNote {
        ImportNote { path: path.into(), content: format!("---\n{frontmatter}\n---\n{body}") }
    }

    const SETTINGS: &str = r##"{
        "equipos": [
            { "name": "Acme - Sprint 6 - Q3", "color": "#e08020" },
            { "name": "Personal", "color": "#2e6db0" },
            { "name": "Vacío", "color": "#888888" }
        ],
        "workflows": [
            { "id": "ticket", "name": "Ciclo de vida", "start": "validar", "nodes": [
                { "id": "validar", "type": "decision", "label": "¿Claro?", "branches": [{ "label": "Claro", "next": "abrir" }] },
                { "id": "abrir", "type": "step", "label": "Abrir ticket", "next": null }
            ] },
            { "id": "roto", "name": "Roto", "start": "x", "nodes": [] }
        ]
    }"##;

    fn source() -> ImportSource {
        ImportSource {
            notes: vec![
                note(
                    "Migrar API.md",
                    "tarea: Migrar API\ndetalle: |-\n  Pasar a v2.\n  Sin cortes.\nestado: En progreso\nequipo: Acme - Sprint 6 - Q3\nprioridad: Alta\ndedicado: 4\nestimacion: 10\nparent: \"\"\norder: -20\nworkflow: ticket\nworkflow_current: abrir\nworkflow_history:\n  - node: validar\n    action: decision\n    branch: Claro\n    ts: 2026-07-01T12:00:00.000Z",
                    "\n# Migrar API\n\nPasar a v2. Sin cortes.\n\nNotas: [doc](x.md)\n",
                ),
                note(
                    "sub/Escribir tests.md",
                    "tarea: \"Escribir \\\"tests\\\"\"\nestado: Completado\nequipo: Personal\nprioridad: Urgente\ndedicado: 1.5\nestimacion: 1\nparent: Migrar API\norder: 10",
                    "",
                ),
                note("Nieta.md", "tarea: Nieta\nestado: Cancelado\nparent: '[[Escribir tests]]'", ""),
                note("Comprar.md", "tarea: Comprar\ndetalle: Pan\nequipo: Personal\norder: 5\nworkflow: borrado", "# Comprar\n"),
                note("Suelta.md", "estado: raro\nparent: No existe", "Texto"),
                ImportNote { path: "Apuntes.md".into(), content: "Una nota".into() },
                note("Rota.md", "tarea: [sin cerrar", ""),
            ],
            settings: Some(SETTINGS.into()),
        }
    }

    fn import(plan: TaskImportPlan) -> (Vec<TaskBoardDto>, Vec<TaskWorkflowDto>, Vec<TaskTicketDto>) {
        match plan.mutation {
            Some(TaskMutationDto::Import { boards, workflows, tickets }) => (boards, workflows, tickets),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn teams_become_boards_and_notes_become_tasks() {
        let plan = plan_import(&source(), &library(Vec::new(), Vec::new(), Vec::new())).unwrap();
        let preview = plan.preview.clone();
        assert_eq!(preview.summary, "3 tareas nuevas y 2 subtareas nuevas");
        assert_eq!(
            preview.boards.iter().map(|board| (board.name.as_str(), board.color.as_str(), board.tasks)).collect::<Vec<_>>(),
            [("Acme - Sprint 6 - Q3", "#FFB86B", 3), ("Personal", "#6C8EFF", 1), ("Vacío", "#64748B", 0), ("default", "#64748B", 1)]
        );
        assert_eq!(preview.workflows, [TaskImportWorkflowDto { name: "Ciclo de vida".into(), is_new: true }]);
        assert_eq!(preview.skipped.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(), ["Apuntes.md", "Rota.md"]);
        assert_eq!(preview.warnings.len(), 4, "{:?}", preview.warnings);

        let (_, workflows, tickets) = import(plan);
        assert_eq!(workflows.len(), 1);
        let ticket = |title: &str| tickets.iter().find(|ticket| ticket.summary.title == title).expect(title);
        let api = ticket("Migrar API");
        assert_eq!((api.summary.state, api.summary.priority), (TaskState::InProgress, TaskPriority::High));
        assert_eq!((api.dedicated_hours, api.estimated_hours), (4.0, 10.0));
        // The title and the detail the plugin repeats in the note come once.
        assert_eq!(api.content, "Pasar a v2. Sin cortes.\n\nNotas: [doc](x.md)");
        let state = api.workflow.as_ref().expect("workflow");
        assert_eq!((state.current.as_deref(), state.history.len()), (Some("abrir"), 1));
        assert_eq!(state.history[0].at_unix_ms, 1_782_907_200_000);
        // A subtask follows its main task's board, whatever its own team was.
        let tests = ticket("Escribir \"tests\"");
        assert_eq!(tests.summary.state, TaskState::Completed);
        assert_eq!(tests.summary.board_id, api.summary.board_id);
        assert_eq!(tests.summary.parent_ticket_id.as_ref(), Some(&api.summary.ticket_id));
        assert_eq!(ticket("Nieta").summary.parent_ticket_id.as_ref(), Some(&api.summary.ticket_id));
        assert_eq!(ticket("Comprar").content, "Pan");
        let loose = ticket("Suelta");
        assert_eq!((loose.summary.state, loose.summary.board_id.as_str(), loose.content.as_str()), (TaskState::Pending, "default", "Texto"));
    }

    #[test]
    fn the_library_accepts_the_import_and_a_second_one_brings_only_what_is_new() {
        use crate::task_manager_tools::{
            InMemoryTaskManager, TaskManagerContextDto, TaskManagerMutationPort, TaskMutationApplyRequestDto, TaskMutationRequestDto,
        };
        let manager = InMemoryTaskManager::new();
        manager.add_library("library").unwrap();
        manager.add_user("library", "user-owner").unwrap();
        let context = TaskManagerContextDto::new("library", "user-owner").unwrap();
        let apply = |key: &str, mutation: TaskMutationDto| {
            manager
                .preview_mutation(&TaskMutationRequestDto { context: context.clone(), operation_id: key.into(), idempotency_key: key.into(), mutation })
                .expect("preview");
            manager
                .apply_mutation(&TaskMutationApplyRequestDto { context: context.clone(), operation_id: key.into(), idempotency_key: key.into(), confirmed: true })
                .expect("apply");
        };
        let snapshot = || manager.read_snapshot(&context).unwrap();
        apply("first", plan_import(&source(), &snapshot()).unwrap().mutation.unwrap());

        let again = plan_import(&source(), &snapshot()).unwrap();
        assert_eq!((again.preview.summary.as_str(), again.preview.can_import), ("Ya está todo importado.", false));
        assert!(again.mutation.is_none() && !again.preview.workflows[0].is_new);

        let mut more = source();
        more.notes.push(note("Otro paso.md", "tarea: Otro paso\nparent: Migrar API\norder: 1", ""));
        let plan = plan_import(&more, &snapshot()).unwrap();
        assert_eq!(plan.preview.summary, "0 tareas nuevas y 1 subtarea nueva; 5 ya estaban importadas");
        let mutation = plan.mutation.clone().unwrap();
        let (boards, workflows, tickets) = import(plan);
        assert!(boards.is_empty() && workflows.is_empty());
        // After the subtasks that were there.
        assert_eq!((tickets[0].summary.parent_ticket_id.clone(), tickets[0].order), (Some(ticket_id("Migrar API.md")), 30.0));
        apply("second", mutation);
        assert_eq!(snapshot().tickets.len(), 6);
    }

    #[test]
    fn a_folder_without_the_plugin_says_so() {
        let plan = plan_import(&ImportSource::default(), &library(Vec::new(), Vec::new(), Vec::new())).unwrap();
        assert!(!plan.preview.can_import && plan.mutation.is_none());
        assert!(plan.preview.summary.contains("«Tareas»"));
        assert_eq!(plan.preview.warnings.len(), 1);
    }

    #[test]
    fn subtasks_in_a_circle_come_as_main_tasks() {
        let source = ImportSource {
            notes: vec![note("A.md", "parent: B", ""), note("B.md", "parent: A", "")],
            settings: Some("{}".into()),
        };
        let (_, _, tickets) = import(plan_import(&source, &library(Vec::new(), Vec::new(), Vec::new())).unwrap());
        assert!(tickets.iter().all(|ticket| ticket.summary.parent_ticket_id.is_none()));
    }
}
