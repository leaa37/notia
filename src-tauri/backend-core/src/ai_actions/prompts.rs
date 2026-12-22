//! What the agent reads when an action runs. The run is a turn of the
//! Owner's Telegram chat, so it has the Owner's rules, memory, thoughts and
//! tools; this section of the system prompt says why it started and how to
//! answer, and the request carries the action's prompt as written.

use serde::{Deserialize, Serialize};

use crate::agent_autonomy::SILENCE_MARKER;

use super::{AiActionKind, AiActionRun, RunStatus};

/// Prefix of the message of a test run («Probar ahora»).
pub const TEST_PREFIX: &str = "[Prueba]";
/// The thought of a sent message stays within `MAX_THOUGHT_CHARS` with the
/// action's name.
const MAX_SENT_CHARS: usize = 800;
const MAX_SUMMARY_CHARS: usize = 300;
/// Messages of earlier runs a run reads, so it does not repeat them.
const RECENT_MESSAGES: usize = 3;

/// The prompt of the hourly review Notia sets up in every library.
pub const HOURLY_REVIEW_PROMPT: &str = "Revisá mi agenda, mis tareas, mi rutina, mi correo y mis finanzas, y comparalo con tus pensamientos. Decidí si hay algo para recordarme, preguntarme o proponerme ahora: un recordatorio, una pregunta o una propuesta concreta para organizar mi rutina, agenda, tareas o correo. No cambies nada por tu cuenta: si algo conviene cambiarlo, proponelo y lo hacemos si te digo que sí. No repitas avisos, preguntas ni propuestas que tus pensamientos dicen que ya me hiciste, salvo que haya novedades o se acerque el momento, y respetá mis reglas de horarios. Si nada vale un mensaje, respondé exactamente [SIN_MENSAJE].";

/// A run that finds something with an end proposes a task instead of
/// chasing it run after run.
const TASK_FROM_A_RUN: &str = "Si en esta ejecución encontrás algo que tiene un final y lleva muchos pasos o esperar a otros (por ejemplo, un correo que pide gestionar algo hasta resolverlo), no lo resuelvas acá ni lo sigas de ejecución en ejecución: revisá con list_ai_tasks que no haya ya una Tarea IA para eso y, si no la hay, proponela con create_ai_task (el Owner la confirma por Telegram, así que no cambia nada por su cuenta) y contalo en tu mensaje. Lo que se repite sigue siendo trabajo de esta acción.";

/// A proposal nobody answered waits, instead of coming back every run.
pub const PENDING_PROPOSALS: &str = "Una propuesta o pregunta que tus pensamientos dicen que ya le hiciste y no respondió queda pendiente: no la repitas en las ejecuciones siguientes del mismo día, salvo que haya novedades o se acerque su plazo, y al día siguiente recordala una sola vez, junta con las demás bajo «Pendiente de antes». Si contestó (sí, no o más tarde), anotalo con add_agent_thought para darla por resuelta. Si lo que proponés lo podés hacer vos sin cambiar datos (leer, revisar, buscar), hacelo y contá el resultado en lugar de ofrecerlo.";

/// What the system prompt needs to know about the action that runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledActionPrompt {
    pub name: String,
    pub kind: AiActionKind,
    /// When it runs, as its card says it («Cada 3 h · 09 a 21 h»).
    pub when: String,
    pub test: bool,
    /// What its last runs sent, newest first.
    #[serde(default)]
    pub recent_messages: Vec<String>,
    /// When its previous run ended («hoy 14:00»), so this one looks at what
    /// changed since then instead of sweeping everything again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_run: Option<String>,
    /// What the other actions sent today («09:00 «Saludo»: …»), oldest
    /// first, so a review does not repeat a notice another one gave.
    #[serde(default)]
    pub sent_today: Vec<String>,
}

/// Messages the other actions sent today (`runs` oldest first, finished
/// today), as «HH:MM «acción»: texto»; silent runs are skipped.
pub fn sent_today(runs: &[AiActionRun], action_id: Option<&str>, zone: &jiff::tz::TimeZone) -> Vec<String> {
    let mut sent = runs
        .iter()
        .filter(|run| run.status == RunStatus::Success && (action_id.is_none() || run.action_id.as_deref() != action_id))
        .filter_map(|run| {
            let summary = run.output_summary.as_deref().filter(|summary| !summary.trim().is_empty() && *summary != SILENT_SUMMARY)?;
            let time = jiff::Timestamp::from_millisecond(run.finished_at_ms?).ok()?.to_zoned(zone.clone()).strftime("%H:%M").to_string();
            Some(format!("{time} «{}»: {summary}", bounded(&run.action_name, 80)))
        })
        .collect::<Vec<_>>();
    // The newest ones, if the day was long.
    if sent.len() > MAX_SENT_TODAY {
        sent.drain(..sent.len() - MAX_SENT_TODAY);
    }
    sent
}

/// Messages of other actions a run reads.
const MAX_SENT_TODAY: usize = 12;

/// When the previous finished run of an action ended (`runs` oldest first),
/// as «hoy 14:00»; `None` for its first run.
pub fn previous_run(runs: &[AiActionRun], current_run_id: &str, zone: &jiff::tz::TimeZone, today: jiff::civil::Date) -> Option<String> {
    runs.iter()
        .rev()
        .filter(|run| run.id != current_run_id && run.status == RunStatus::Success)
        .find_map(|run| run.finished_at_ms)
        .map(|ms| super::labels::next_label(zone, ms, today))
}

/// What the last runs of an action sent (`runs` oldest first, as stored),
/// newest first; runs that sent nothing are skipped.
pub fn recent_messages(runs: &[AiActionRun]) -> Vec<String> {
    runs.iter()
        .rev()
        .filter(|run| run.status == RunStatus::Success)
        .filter_map(|run| run.output_summary.as_deref())
        .filter(|summary| !summary.trim().is_empty() && *summary != SILENT_SUMMARY)
        .take(RECENT_MESSAGES)
        .map(str::to_string)
        .collect()
}

/// System prompt section of a run.
pub fn action_guidance(action: &ScheduledActionPrompt) -> String {
    let kind = match action.kind {
        AiActionKind::Reminder => "recordatorio",
        AiActionKind::OneShot => "acción de una vez",
        AiActionKind::Recurring => "acción recurrente",
    };
    let mut lines = vec![
        format!(
            "Ejecución programada de Notia: te despertó la acción «{}» ({kind}, {}), no un mensaje recién escrito. El pedido es el prompt que el Owner dejó configurado.",
            action.name, action.when
        ),
        "Usá tus reglas, tu memoria, tus pensamientos y tus herramientas como en cualquier pedido del Owner.".to_string(),
        "Tu respuesta final es el mensaje que le llega por Telegram: breve, directo y en Markdown simple, nunca en HTML.".to_string(),
        "Respetá el largo, el tono y el formato que pide el prompt: si pide una o dos líneas o un máximo de caracteres, cumplilo; si no pide negritas, listas ni emoji, no los uses. Revisá tu texto contra esas pautas antes de terminar.".to_string(),
    ];
    match action.kind {
        AiActionKind::Reminder => lines.push(
            "Es un recordatorio: redactá un aviso breve y accionable a partir del prompt (qué tiene que hacer y, si ayuda, el dato que necesita). No hagas tareas largas ni cambies datos.".to_string(),
        ),
        AiActionKind::OneShot | AiActionKind::Recurring => {
            lines.push("Ejecutá el prompt como una tarea y respondé con el resultado. Si un cambio necesita confirmación, pedila como siempre: el Owner la ve en Telegram.".to_string());
            lines.push(format!(
                "Si el prompt pide avisar solo cuando haya algo y no hay nada que valga un mensaje, respondé exactamente {SILENCE_MARKER} y nada más."
            ));
            lines.push(TASK_FROM_A_RUN.to_string());
        }
    }
    if !action.recent_messages.is_empty() {
        lines.push(format!(
            "Lo que mandaron las últimas ejecuciones de esta acción, de la más nueva a la más vieja. No repitas su texto ni su enfoque; si la acción pide algo nuevo cada vez (una frase, una idea), cambiá de tema y de forma:
{}",
            action.recent_messages.iter().map(|message| format!("- {message}")).collect::<Vec<_>>().join("
")
        ));
    }
    if !action.sent_today.is_empty() {
        lines.push(format!(
            "Lo que ya le mandaron hoy otras acciones (hora, acción y mensaje). No repitas esos avisos, recordatorios ni propuestas salvo que haya novedades:\n{}",
            action.sent_today.iter().map(|message| format!("- {message}")).collect::<Vec<_>>().join("\n")
        ));
    }
    if let Some(previous) = action.previous_run.as_deref() {
        lines.push(format!(
            "La ejecución anterior de esta acción terminó {previous}. Mirá sobre todo lo que cambió desde entonces (correos que llegaron después, eventos o vencimientos nuevos o que se acercan, tareas que cambiaron): lo que ya estaba entonces y no cambió ya lo evaluó esa ejecución, así que no lo vuelvas a informar ni a analizar en detalle. Los correos de promociones, redes sociales o newsletters que ya estaban no son novedad aunque sigan sin leer."
        ));
    }
    lines.push(PENDING_PROPOSALS.to_string());
    lines.push("Antes de terminar, guardá con add_agent_thought lo que hiciste o decidiste, así la próxima ejecución no repite lo mismo.".to_string());
    if action.test {
        lines.push("Es una prueba pedida desde el panel de Acciones IA: hacé lo mismo que en una ejecución real.".to_string());
    }
    lines.join("\n")
}

/// The request of a run: the action's prompt with when and why it runs.
pub fn action_request(name: &str, prompt: &str, now_label: &str, test: bool) -> String {
    let origin = if test { "Prueba de acción de Notia" } else { "Acción programada de Notia" };
    format!("[{origin} · {now_label} · «{name}»]\n{}", prompt.trim())
}

/// Whether the answer of a run is silence: nothing is sent. A reminder
/// always writes.
/// What the agent reads of the workflow an action ran before its prompt.
pub fn workflow_section(view: &crate::workflows::run::RunView, output: Option<&serde_json::Map<String, serde_json::Value>>) -> String {
    use crate::workflows::run::RunStatus;
    let status = match view.status {
        RunStatus::Completed => "terminó bien".to_string(),
        RunStatus::Stopped => format!("se detuvo a propósito: {}", view.stop_reason.as_deref().unwrap_or("sin motivo")),
        _ => format!("falló: {}", view.error.as_deref().unwrap_or("sin detalle")),
    };
    let mut text = format!("Antes de este pedido, Notia corrió el workflow «{}» (corrida {}): {status}.", view.workflow, view.id);
    if let Some(output) = output {
        let json = serde_json::to_string_pretty(&serde_json::Value::Object(output.clone())).unwrap_or_default();
        let json = if json.chars().count() > 12_000 { format!("{}…", json.chars().take(12_000).collect::<String>()) } else { json };
        text.push_str(&format!(" Su salida:\n```json\n{json}\n```"));
    }
    if view.status != RunStatus::Completed {
        text.push_str(" Contale al Owner qué pasó.");
    }
    text
}

/// The run's summary in the action's history: the workflow, its run and
/// how it ended.
pub fn workflow_summary(view: &crate::workflows::run::RunView) -> String {
    let short = view.id.chars().take(8).collect::<String>();
    let detail = match (&view.stop_reason, &view.error) {
        (Some(reason), _) => format!(": {reason}"),
        (None, Some(error)) => format!(": {error}"),
        _ => String::new(),
    };
    bounded(&format!("Workflow {} · corrida {short} · {}{detail}", view.workflow, view.status.label().to_lowercase()), MAX_SUMMARY_CHARS)
}

/// The fixed message of an action without a prompt whose workflow failed.
pub fn workflow_failure_message(action: &str, view: &crate::workflows::run::RunView) -> String {
    format!(
        "**La acción «{action}» no pudo terminar.** El workflow {} falló: {}",
        view.workflow,
        view.error.as_deref().unwrap_or("sin detalle")
    )
}

pub fn is_silent(kind: AiActionKind, answer: &str) -> bool {
    kind != AiActionKind::Reminder && crate::agent_autonomy::is_silent(answer)
}

/// The message that reaches Telegram.
pub fn outgoing_message(answer: &str, test: bool) -> String {
    if test {
        format!("{TEST_PREFIX} {}", answer.trim())
    } else {
        answer.trim().to_string()
    }
}

fn bounded(value: &str, max: usize) -> String {
    let collapsed = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max {
        return collapsed;
    }
    format!("{}…", collapsed.chars().take(max).collect::<String>().trim_end())
}

/// What the run keeps of its answer, for its history.
pub fn output_summary(answer: &str) -> String {
    bounded(answer, MAX_SUMMARY_CHARS)
}

/// Summary of a run that sent nothing.
pub const SILENT_SUMMARY: &str = "Sin mensaje: no había nada para avisar.";

/// The thought Notia keeps for each message an action sent, so the next
/// runs know what was already said.
pub fn sent_thought(name: &str, message: &str) -> String {
    format!("Por la acción «{}» le escribí por Telegram: {}", bounded(name, 80), bounded(message, MAX_SENT_CHARS))
}
