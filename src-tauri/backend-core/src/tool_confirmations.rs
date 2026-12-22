//! Which operations of the agent ask for confirmation in a library.
//!
//! The catalog marks the tools that ask (`requires_confirmation`). The Owner
//! may turn that off per tool in Configuración → IA → Confirmaciones; the
//! library keeps the tools turned off in `ia.skipConfirmation`, so a tool
//! added later asks until someone turns it off. A tool turned off runs as
//! with «Confirmar todos» (see `AgentRuntimeOptions::auto_confirmed_tools`).
//! The everyday records of Salud, Gimnasio and Rutina are not in the list:
//! they have their own switch, «Registrar sin confirmar» (`auto_confirm`).

use std::collections::{BTreeSet, HashSet};

use serde::Serialize;
use serde_json::Value;

use crate::auto_confirm::{records_of, AUTO_CONFIRM_AREAS};
use crate::catalog::canonical_tool_catalog;
use crate::tool_routing::tool_area;

/// Key of the `ia` section with the tools that run without asking.
pub const SKIP_CONFIRMATION_KEY: &str = "skipConfirmation";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmableToolDto {
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmationGroupDto {
    pub id: String,
    pub label: String,
    pub tools: Vec<ConfirmableToolDto>,
}

/// Groups of the settings list, in the order they are shown.
const GROUPS: [(&str, &str); 16] = [
    ("biblioteca", "Biblioteca"),
    ("tareas", "Task Manager"),
    ("finanzas", "Finanzas"),
    ("correo", "Gmail y Google Calendar"),
    ("whatsapp", "WhatsApp"),
    ("agenda", "Agenda"),
    ("rutina", "Rutina"),
    ("salud", "Salud"),
    ("gimnasio", "Gimnasio"),
    ("recetas", "Recetas"),
    ("reunion", "Meeting"),
    ("acciones", "Acciones IA"),
    ("tareas-ia", "Tareas IA"),
    ("navegador", "Navegador"),
    ("terminal", "Terminal"),
    ("scripts", "Scripts y workflows"),
];

fn group_of(name: &str) -> &'static str {
    if name == crate::terminal::TERMINAL_TOOL {
        return "terminal";
    }
    match tool_area(name) {
        Some(area) => area.id(),
        None if crate::ai_tasks::tools::is_ai_task_write_tool(name) => "tareas-ia",
        None => "otras",
    }
}

/// What each operation does, for the person choosing.
fn label(name: &str) -> &'static str {
    match name {
        // Biblioteca
        "apply_markdown_edit" => "Editar una nota",
        "apply_multi_document_markdown_edit" => "Editar varias notas a la vez",
        "create_library_note" => "Crear una nota",
        "replace_library_document" => "Reemplazar un documento entero",
        "delete_library_document" => "Borrar un documento",
        "move_library_entry" => "Mover o renombrar un archivo o carpeta",
        "export_document" => "Exportar un documento a PDF o DOCX",
        "undo_ai_operation" => "Deshacer un cambio de la IA",
        // The chat of a published wiki, on its site
        "wiki_edit_page" => "Editar una página de la wiki (chat de la wiki)",
        "wiki_write_page" => "Reescribir una página de la wiki (chat de la wiki)",
        "wiki_create_page" => "Crear una página en la wiki (chat de la wiki)",
        // Task Manager
        "create_task_ticket" => "Crear un ticket",
        "update_task_fields" => "Cambiar los datos de un ticket",
        "replace_task_content" => "Reemplazar la descripción de un ticket",
        "change_task_state" => "Cambiar el estado de un ticket",
        "change_task_priority" => "Cambiar la prioridad",
        "bulk_update_tasks" => "Cambiar varios tickets a la vez",
        "duplicate_task" => "Duplicar un ticket",
        "archive_task" => "Archivar un ticket",
        "restore_task" => "Restaurar un ticket",
        "add_task_comment" => "Comentar un ticket",
        "update_task_comment" => "Editar un comentario",
        "delete_task_comment" => "Borrar un comentario",
        "add_task_subtask" => "Agregar una subtarea",
        "toggle_task_subtask" => "Marcar una subtarea",
        "set_task_dependencies" => "Cambiar las dependencias",
        "set_task_people" => "Asignar personas",
        "set_task_project" => "Cambiar el proyecto",
        "set_task_time" => "Cargar tiempo trabajado",
        "set_task_block_note" => "Anotar por qué está bloqueado",
        "start_task_timer" => "Iniciar el cronómetro",
        "pause_task_timer" => "Pausar el cronómetro",
        "move_task_board" => "Mover un ticket a otro tablero",
        "set_task_workflow" => "Cambiar el workflow de un ticket",
        "advance_task_workflow" => "Avanzar el workflow de un ticket",
        "add_task_board_member" => "Agregar un miembro al tablero",
        "remove_task_board_member" => "Quitar un miembro del tablero",
        "add_task_board_project" => "Agregar un proyecto al tablero",
        "remove_task_board_project" => "Quitar un proyecto del tablero",
        "update_task_board_calendar" => "Cambiar el calendario del tablero",
        // Finanzas
        "save_finance_expense" => "Cargar un gasto",
        "save_finance_income" => "Cargar un ingreso",
        "save_finance_salary" => "Cargar o cambiar un sueldo",
        "save_finance_card_purchase" => "Cargar una compra con tarjeta",
        "pay_finance_card" => "Pagar el resumen de una tarjeta",
        "pay_finance_card_taxes" => "Pagar los impuestos de una tarjeta",
        "pay_finance_loan_installment" => "Pagar la cuota de un préstamo",
        "pay_finance_service" => "Pagar un servicio",
        "save_finance_savings_movement" => "Cargar un movimiento de ahorro",
        "save_finance_dollar_exchange" => "Cargar una compra o venta de dólares",
        "save_finance_setup" => "Cambiar la configuración de Finanzas",
        "delete_finance_record" => "Borrar un registro",
        // Gmail y Google Calendar
        "send_gmail_message" => "Enviar un correo",
        "trash_gmail_messages" => "Mandar correos a la papelera",
        "move_gmail_messages" => "Mover correos a una etiqueta",
        "mark_gmail_spam" => "Marcar correos como spam",
        "mark_gmail_read" => "Marcar correos como leídos",
        "create_calendar_event" => "Crear un evento en Google Calendar",
        // WhatsApp
        "whatsapp_send_message" => "Enviar un mensaje",
        "whatsapp_send_file" => "Enviar un archivo",
        // Agenda
        "create_agenda_event" => "Agendar un evento",
        "delete_agenda_event" => "Borrar un evento",
        "add_agenda_note" => "Anotar un pendiente del día",
        "set_agenda_note_done" => "Marcar un pendiente como hecho",
        "delete_agenda_note" => "Borrar un pendiente",
        // Rutina
        "set_routine_completions" => "Marcar hábitos como hechos",
        "save_routine" => "Crear o cambiar una rutina",
        "delete_routine" => "Borrar una rutina",
        "save_routine_task" => "Crear o cambiar una tarea de rutina",
        "set_routine_task_status" => "Pausar o activar una tarea de rutina",
        "reorder_routine_tasks" => "Reordenar las tareas de una rutina",
        "delete_routine_task" => "Borrar una tarea de rutina",
        "restore_routine_task" => "Restaurar una tarea de rutina",
        "set_routine_goal" => "Cambiar una meta de la rueda de la vida",
        // Salud
        "log_meal" => "Registrar una comida",
        "update_meal" => "Corregir una comida",
        "log_weight" => "Registrar el peso",
        "log_water" => "Registrar el agua",
        "log_steps" => "Registrar los pasos",
        "log_sleep" => "Registrar el sueño",
        "save_body_measurement" => "Registrar una medición de la balanza",
        "save_health_profile" => "Cambiar el perfil",
        "set_weight_goal" => "Cambiar el peso objetivo",
        "set_health_plan" => "Cambiar el plan de calorías",
        "delete_health_record" => "Borrar un registro",
        // Gimnasio
        "control_gym_session" => "Manejar el entrenamiento en curso",
        "log_gym_workout" => "Cargar un entrenamiento",
        "delete_gym_workout" => "Borrar un entrenamiento",
        "update_gym_workout" => "Cambiar un entrenamiento guardado",
        "save_gym_routine" => "Crear o cambiar una rutina de entrenamiento",
        "delete_gym_routine" => "Borrar una rutina de entrenamiento",
        "save_gym_exercise" => "Crear o cambiar un ejercicio",
        "delete_gym_exercise" => "Borrar un ejercicio",
        "save_gym_equipment" => "Crear o cambiar un equipo",
        "set_gym_equipment" => "Elegir el equipamiento disponible",
        "delete_gym_equipment" => "Borrar un equipo",
        // Recetas
        "create_recipe" => "Crear una receta",
        "update_recipe" => "Cambiar una receta",
        "delete_recipe" => "Borrar una receta",
        // Meeting
        "add_meeting_notes" => "Agregar a las Notas IA",
        "update_meeting_notes" => "Cambiar las Notas IA",
        "correct_meeting_transcript" => "Corregir la transcripción",
        "rename_meeting_speakers" => "Nombrar a los hablantes",
        "identify_meeting_speakers" => "Buscar los nombres de los hablantes",
        "set_meeting_ai_context" => "Cambiar el contexto de la IA de la reunión",
        // Acciones IA
        "create_ai_action" => "Crear una acción",
        "update_ai_action" => "Cambiar una acción",
        "set_ai_action_enabled" => "Pausar o activar una acción",
        "run_ai_action_now" => "Ejecutar una acción ahora",
        "retry_ai_action_run" => "Reintentar una ejecución",
        "delete_ai_action" => "Borrar una acción",
        // Tareas IA
        "create_ai_task" => "Crear una Tarea IA",
        "resume_ai_task" => "Reanudar una Tarea IA",
        "review_ai_task" => "Responder la revisión de una Tarea IA",
        "cancel_ai_task" => "Cancelar una Tarea IA",
        "delete_ai_task" => "Borrar una Tarea IA",
        "pause_ai_task" => "Pausar una Tarea IA",
        "edit_ai_task_step" => "Cambiar el pedido de un paso de una Tarea IA",
        "guide_ai_task" => "Darle una indicación al agente de una Tarea IA",
        // Navegador
        "browser_click" => "Hacer clic",
        "browser_type" => "Escribir en un campo",
        "browser_press_key" => "Apretar una tecla",
        "browser_select_option" => "Elegir una opción de una lista",
        "browser_drag" => "Arrastrar un elemento",
        // Terminal y scripts
        "run_terminal_command" => "Ejecutar un comando",
        "save_agent_script" => "Crear o cambiar un script",
        "save_workflow" => "Crear o cambiar un workflow",
        "delete_workflow" => "Borrar un workflow",
        _ => "",
    }
}

/// Whether «Registrar sin confirmar» decides if this tool asks.
fn has_its_own_switch(name: &str) -> bool {
    AUTO_CONFIRM_AREAS.iter().any(|area| records_of(*area).contains(&name))
}

/// Names of the tools that ask for confirmation in the catalog and are
/// turned off here.
fn confirmable_names() -> HashSet<String> {
    canonical_tool_catalog()
        .into_iter()
        .filter(|tool| tool.requires_confirmation && !has_its_own_switch(&tool.name))
        .map(|tool| tool.name)
        .collect()
}

/// Every operation that asks for confirmation, grouped as the settings
/// show them. A tool without a label shows its name.
pub fn confirmation_groups() -> Vec<ConfirmationGroupDto> {
    let tools = confirmable_names().into_iter().collect::<BTreeSet<_>>();
    let entry = |name: &String| ConfirmableToolDto {
        name: name.clone(),
        label: match label(name) {
            "" => name.clone(),
            text => text.to_string(),
        },
    };
    let mut groups = GROUPS
        .iter()
        .map(|(id, title)| ConfirmationGroupDto {
            id: id.to_string(),
            label: title.to_string(),
            tools: tools.iter().filter(|name| group_of(name) == *id).map(entry).collect(),
        })
        .collect::<Vec<_>>();
    let others = tools.iter().filter(|name| !GROUPS.iter().any(|(id, _)| group_of(name) == *id)).map(entry).collect::<Vec<_>>();
    groups.push(ConfirmationGroupDto { id: "otras".into(), label: "Otras".into(), tools: others });
    groups.retain(|group| !group.tools.is_empty());
    groups
}

/// The `skipConfirmation` list as it is saved: only tools that ask for
/// confirmation, without repeats, sorted.
pub fn normalize_skip_confirmation(value: Option<&Value>) -> Vec<String> {
    let Some(list) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let confirmable = confirmable_names();
    let names = list
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|name| confirmable.contains(*name))
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    names.into_iter().collect()
}

/// Tools of a library that run without asking, from its configuration.
pub fn auto_confirmed_tools(config: &Value) -> HashSet<String> {
    normalize_skip_confirmation(config.get("ia").and_then(|ia| ia.get(SKIP_CONFIRMATION_KEY))).into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_operation_that_asks_has_a_label_and_a_group() {
        let groups = confirmation_groups();
        assert!(groups.iter().all(|group| group.id != "otras"), "{:?}", groups.last());
        let tools = groups.iter().flat_map(|group| &group.tools).collect::<Vec<_>>();
        let missing = tools.iter().filter(|tool| tool.label == tool.name).map(|tool| tool.name.as_str()).collect::<Vec<_>>();
        assert!(missing.is_empty(), "sin etiqueta: {missing:?}");
        let expected = canonical_tool_catalog().iter().filter(|tool| tool.requires_confirmation && !has_its_own_switch(&tool.name)).count();
        assert_eq!(tools.len(), expected);
        let group = |name: &str| groups.iter().find(|group| group.tools.iter().any(|tool| tool.name == name)).map(|group| group.id.as_str());
        assert_eq!(group("run_terminal_command"), Some("terminal"));
        assert_eq!(group("create_ai_task"), Some("tareas-ia"));
        assert_eq!(group("send_gmail_message"), Some("correo"));
        // Reading never asks, so it is not offered.
        assert_eq!(group("read_library_document"), None);
        // A record has its own switch; what is not a record is here.
        assert_eq!((group("log_meal"), group("delete_health_record")), (None, Some("salud")));
    }

    #[test]
    fn only_operations_that_ask_are_kept_turned_off() {
        let value = json!([" send_gmail_message ", "send_gmail_message", "read_library_document", "inventada", 3, "log_meal", "delete_recipe"]);
        assert_eq!(normalize_skip_confirmation(Some(&value)), vec!["delete_recipe", "send_gmail_message"]);
        assert!(normalize_skip_confirmation(None).is_empty());
        let config = json!({ "ia": { "skipConfirmation": ["add_agenda_note"] } });
        assert_eq!(auto_confirmed_tools(&config), HashSet::from(["add_agenda_note".to_string()]));
        assert!(auto_confirmed_tools(&json!({})).is_empty());
    }
}
