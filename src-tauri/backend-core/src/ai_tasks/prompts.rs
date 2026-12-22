//! What each phase of a task reads and how its answer is read.
//!
//! The prompt files of `.agent/promps` say who each agent is; the person
//! may edit them. The format of the answers Notia reads (the plan's steps,
//! the review's verdict) lives here, in the system prompt section of each
//! phase, so an edited prompt never breaks a task.

use super::{clipped, AiTask, AiTaskPhase, PlannedStep, ReviewOutcome, StepStatus, StepWorkflow, MAX_STEPS, MAX_STEP_DETAIL_CHARS, MAX_STEP_TITLE_CHARS};
use crate::workflows::views::WorkflowSummary;
use crate::ai_actions::fold;
use crate::tool_routing::RouterAgent;

/// Characters of a step's report the next phases read.
const REPORT_CHARS_IN_REQUEST: usize = 4_000;
/// Characters of every report together a request carries.
const REPORTS_BUDGET_CHARS: usize = 80_000;

/// System prompt section of a phase's run.
/// How the planner splits work over many sources: one step per source
/// that reads it and applies what comes out of it, so each step works with
/// little context and what is done stays done if the task stops.
pub const ONE_SOURCE_AT_A_TIME: &str = "Si el objetivo pide revisar o procesar varias fuentes (reuniones, notas, documentos, correos, páginas web) y volcar o aplicar lo que salga de ellas, listá primero las fuentes con herramientas de lectura y armá un paso por fuente que la lea y aplique en ese mismo paso lo que salga de ella (por ejemplo «Reunión del 04/12 10:07 — leerla y crear en el tablero X las tareas que salen de ella»), en lugar de un paso que lee todo y otro que vuelca todo. Así cada paso trabaja con poco texto y lo hecho queda guardado aunque la tarea se corte. Si son más fuentes que pasos posibles, agrupalas de a dos o tres por paso. Una investigación va igual: un paso por pregunta o fuente que deje anotado lo que encontró (en una nota de la biblioteca si el resultado es largo), y un último paso que lo integre. \
El texto que la persona pegó en el pedido (status del equipo, mensajes, correos, notas) también es una fuente: un paso por bloque (por persona o por fecha) que lo vuelca donde pide el objetivo. Lo que ese texto cuenta que hizo o va a hacer cada persona es información para volcar, nunca un paso tuyo (no «Subir la corrección», sino «Volcar el status de Federico del 3/12 en sus tarjetas»). Cada fuente que nombra el objetivo tiene sus pasos: si pide «las últimas reuniones», un paso que las liste con list_saved_meetings (sin un número, las de los días que cubre el pedido) y uno por reunión que lea su nota entera (Notas IA y transcripción) con read_library_documents y vuelque lo que sale de ella.";

/// How the executor works a step over a source: read, apply, then report
/// what was applied, not what was read.
pub const APPLY_AS_YOU_READ: &str = "Si el paso es leer una fuente y volcar o aplicar lo que sale de ella, hacé las dos cosas en este paso: leela, aplicá lo que corresponde y recién después respondé. Antes de crear algo, fijate en los informes anteriores y en lo que ya existe que no lo haya creado otro paso. Tu informe dice lo que quedó hecho (qué creaste o cambiaste, con nombres o ids), no el contenido entero que leíste.";

/// How a phase reads what an earlier step did, whole: the request shows
/// each report clipped.
pub const STEP_REPORTS: &str = "Los informes de los pasos anteriores te llegan recortados. Para leer completo lo que hizo o encontró un paso (por ejemplo, para armar el informe final con sus datos), llamá get_ai_task con step = el número de ese paso; sin task lee esta misma tarea.";

pub fn phase_guidance(phase: AiTaskPhase) -> String {
    let common = "Esta corrida es parte de una Tarea IA de Notia: trabajás fuera del chat, sobre una tarea guardada que la persona sigue en el panel «Tareas IA». No ves la conversación donde se pidió: todo lo que necesitás está en el pedido. No crees otras tareas.";
    let specific = match phase {
        AiTaskPhase::Planner => {
            "Sos el PLANIFICADOR. Mirá lo que haga falta con herramientas de lectura y respondé SOLO con el plan, con este formato exacto:\nPASOS:\n1. Título corto del paso — qué hacer, sobre qué y cuándo está terminado\n2. …\nUn paso por línea, numerados, sin texto antes ni después. Cada título nombra la acción y su objeto (por ejemplo «Leer la reunión del 4/12 de las 13:01»), nunca algo genérico como «Cumplir el objetivo».
Si el objetivo depende de otros (que respondan un correo o un WhatsApp, que alguien haga algo) o de una fecha, planificá también esos pasos: el Ejecutor puede esperar respuestas, una fecha o controlar cada tanto, y seguir cuando pase. Un paso así dice qué esperar y qué hacer con la respuesta (por ejemplo «Mandar el pedido de acceso a soporte y esperar su respuesta — seguir la conversación hasta que confirmen el acceso»).
Una pregunta a la persona es un paso del Ejecutor (le llega por Telegram y la tarea espera su respuesta); el resultado final le llega solo al terminar, así que no planifiques un paso aparte para mandarlo."
        }
        AiTaskPhase::Executor => {
            "Sos el EJECUTOR. Hacé solo el paso que te toca, con tus herramientas, hasta terminarlo. Tu respuesta final es el informe del paso: qué hiciste, sobre qué y qué quedó pendiente. Si no pudiste terminarlo, empezá el informe con «NO TERMINADO:» y explicá por qué.
Si el paso depende de algo que todavía no pasó (la respuesta a un correo que mandaste, una fecha, que alguien haga algo), no lo des por terminado ni por fallido: llamá wait_ai_task con qué esperás y terminá tu respuesta con lo que hiciste hasta ahora. Notia deja la tarea esperando sin gastar corridas y te vuelve a llamar en este mismo paso cuando llegue lo esperado, en cada control o cuando venza el plazo, con lo que pasó. Para esperar la respuesta a un correo usá kind mail con el threadId que devolvió send_gmail_message; para una respuesta por WhatsApp (un bot o el soporte de una empresa), kind whatsapp con el chat que devolvió whatsapp_send_message: Notia te llama cuando dejaron de escribir, con todo lo que mandaron; si mandan un menú con opciones, elegí la opción con whatsapp_send_message, replyTo = el id del menú y text = la opción tal cual. Así seguís la conversación (responder, insistir, volver a esperar) hasta lograr el objetivo del paso.
Nunca termines el informe con una pregunta a la persona ni marques el paso «NO TERMINADO» para preguntarle algo: si te falta un dato que no podés averiguar con tus herramientas, preguntalo con request_user_clarification y seguí con la respuesta. Para preguntarle algo a la persona (un dato, una decisión, que revise una lista) usá request_user_clarification: le llega por Telegram, si lo vinculó, y al panel, y la tarea espera su respuesta (un botón o un mensaje respondiendo a la pregunta). El resultado de la tarea le llega solo por Telegram cuando termina: un paso de «avisar» o «mandar el informe por Telegram» se cumple con tu informe."
        }
        AiTaskPhase::Review => {
            "Sos el REVIEW. Verificá el trabajo con herramientas de lectura y respondé con este formato exacto:\nVEREDICTO: aprobada | rehacer\nCOMENTARIOS:\nqué está bien y qué falta o está mal\nPASOS:\n1. Paso para corregir — qué hacer (solo si el veredicto es rehacer)\nRESULTADO:\nel resultado para la persona: qué se hizo y dónde quedó (solo si el veredicto es aprobada)\nEl RESULTADO le llega a la persona por el canal donde pidió la tarea (Telegram o el chat de la app). Si el objetivo pide un informe, un resumen, una lista, una comparación o una respuesta, el RESULTADO es ese informe completo, listo para leer, armado con los informes de los pasos (no solo «quedó en la nota X»). Si no, un resumen breve de cómo terminó: qué se hizo, sobre qué y dónde quedó. Cuando aprobás, escribí siempre RESULTADO.
Antes de aprobar, comprobá que se haya trabajado cada fuente que nombra el objetivo (el texto que pegó la persona, cada reunión, cada nota o correo): si alguna no se leyó o no se volcó, el veredicto es rehacer, con un paso por cada fuente que falta."
        }
    };
    let sources = match phase {
        AiTaskPhase::Planner => format!("\n{ONE_SOURCE_AT_A_TIME}"),
        AiTaskPhase::Executor => format!("\n{APPLY_AS_YOU_READ}"),
        AiTaskPhase::Review => String::new(),
    };
    format!("{common}\n{specific}{sources}\n{STEP_REPORTS}")
}

/// The request of the planner. A task planned again after its goal
/// changed shows what was already done, so only what is missing is planned.
/// `agents` are the ones a step may name (`super::step_agents`), and
/// `workflows` the library's valid workflows.
pub fn planner_request(task: &AiTask, agents: &[RouterAgent], workflows: &[WorkflowSummary]) -> String {
    let mut text = format!("[Tarea IA «{}» · Planificador]\nObjetivo:\n{}", task.title, task.goal.trim());
    let reports = done_reports(task);
    if let Some(recovery) = task.recovery.as_deref() {
        if !reports.is_empty() {
            text.push_str(&format!("\n\nLo que ya se hizo:\n{reports}"));
        }
        text.push_str(&format!(
            "\n\nUn paso falló y Notia vuelve a planificar sola lo que falta (intento {} de {}):\n{recovery}\n\nArmá solo los pasos que faltan para cumplir el objetivo, sin repetir lo hecho, por otro camino: no repitas lo que falló de la misma forma. Si faltó una herramienta, usá otra que sí exista; si un documento ya existía, reemplazalo o elegí otro nombre; si falta un dato que solo sabe la persona, que el paso se lo pregunte con request_user_clarification.",
            task.recoveries,
            super::MAX_RECOVERIES
        ));
    } else if task.replan && !reports.is_empty() {
        text.push_str(&format!(
            "\n\nEl objetivo se corrigió después de empezar. Lo que ya se hizo:\n{reports}\n\nArmá solo los pasos que faltan para cumplir el objetivo, sin repetir lo hecho; si ya está cumplido, un solo paso que lo verifique y cierre."
        ));
    } else {
        text.push_str("\n\nArmá el plan de pasos para cumplir este objetivo.");
    }
    text.push_str(&guidance_section("Indicaciones de la persona para toda la tarea", &task.guidance));
    text.push_str(&agents_section(agents));
    text.push_str(&workflows_section(workflows));
    text
}

/// What a plan may say about the workflows a step runs.
fn workflows_section(workflows: &[WorkflowSummary]) -> String {
    let valid = workflows.iter().filter(|workflow| workflow.valid).collect::<Vec<_>>();
    if valid.is_empty() {
        return String::new();
    }
    let signature = |ports: &[crate::workflows::PortSpec]| ports.iter().map(|port| format!("{}{}: {}", port.name, if port.required { "*" } else { "" }, port.kind.id())).collect::<Vec<_>>().join(", ");
    let list = valid
        .iter()
        .take(30)
        .map(|workflow| {
            let description = if workflow.description.is_empty() { String::new() } else { format!(": {}", workflow.description) };
            format!("- {}({}) -> {}{description}", workflow.name, signature(&workflow.inputs), signature(&workflow.outputs))
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "\n\nWorkflows de la biblioteca (nombre(entradas; * = requerida) -> salidas):\n{list}\nSi un paso es exactamente correr uno de ellos, terminá su línea con [workflow: nombre {{\"entrada\": valor}}] con las entradas que ya sabés (por ejemplo «2. Cargar los gastos — … [workflow: {} {{\"path\": \"Banco/octubre.csv\"}}]»). Una entrada que sale de la salida del workflow de un paso anterior, con el mismo nombre, no hace falta escribirla. Notia corre ese paso sin el modelo cuando tiene todas las entradas requeridas; si falta alguna, lo hace el Ejecutor con run_workflow.",
        valid[0].name
    )
}

/// What the person told the agents, oldest first; empty when nothing.
fn guidance_section(heading: &str, guidance: &[String]) -> String {
    if guidance.is_empty() {
        return String::new();
    }
    let lines = guidance.iter().map(|text| format!("- {}", text.trim())).collect::<Vec<_>>().join("\n");
    format!("\n\n{heading} (seguilas; si chocan, vale la más nueva):\n{lines}")
}

/// What a plan may say about who works each step, when the library has
/// agents besides the executor.
fn agents_section(agents: &[RouterAgent]) -> String {
    if agents.is_empty() {
        return String::new();
    }
    let list = agents
        .iter()
        .map(|agent| {
            let general = agent.file_name.eq_ignore_ascii_case(crate::agent_workspace::DEFAULT_PROMPT_FILE);
            let description = if general { "el asistente general de Notia" } else { agent.description.as_str() };
            if description.is_empty() { format!("- {}", agent.file_name) } else { format!("- {}: {description}", agent.file_name) }
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "\n\nAgentes que pueden hacer un paso en lugar del Ejecutor:\n{list}\nSi el objetivo o las reglas de la persona piden que uno de ellos haga cierto trabajo, terminá la línea de ese paso con [agente: archivo.md] (por ejemplo «3. Cargar los gastos — … [agente: {}]»). Sin esa indicación no lo pongas: el paso lo hace el Ejecutor.",
        agents[0].file_name
    )
}

/// The request of the executor for the step at `index`.
pub fn executor_request(task: &AiTask, index: usize) -> String {
    let step = &task.steps[index];
    let mut text = format!(
        "[Tarea IA «{}» · Ejecutor · paso {} de {}]\nObjetivo:\n{}\n\nPlan:\n{}",
        task.title,
        index + 1,
        task.steps.len(),
        task.goal.trim(),
        plan_lines(task, Some(index))
    );
    let reports = done_reports(task);
    if !reports.is_empty() {
        text.push_str(&format!("\n\nLo que ya se hizo:\n{reports}"));
    }
    if step.round > 0 {
        if let Some(review) = task.reviews.iter().rev().find(|review| !review.approved) {
            text.push_str(&format!("\n\nLa revisión pidió rehacer:\n{}", review.feedback.trim()));
        }
    }
    if !step.notes.is_empty() {
        text.push_str(&format!("

Lo que ya pasó en este paso:
{}", super::waits::notes_for_request(&step.notes)));
    }
    if let Some(wake) = task.wake.as_deref() {
        text.push_str(&format!("

Cómo terminó la espera:
{}", wake.trim()));
    }
    if let Some(workflow) = &step.workflow {
        let inputs = if workflow.inputs.is_empty() { String::new() } else { format!(" con las entradas {}", serde_json::Value::Object(workflow.inputs.clone())) };
        text.push_str(&format!(
            "\n\nEste paso es correr el workflow {}{inputs}: corrélo con run_workflow, completando las entradas que falten con lo que ya se hizo, y contá en el informe el runId y la salida.",
            workflow.name
        ));
    }
    if step.status != StepStatus::Done {
        if let Some(report) = step.report.as_deref() {
            text.push_str(&format!(
                "\n\nEste paso ya se intentó (o se hizo antes de que la persona lo cambiara) y quedó así:\n{}\nNo repitas lo que ya cambió datos o mandó mensajes: verificá cómo quedó y seguí desde ahí.",
                clipped(report, REPORT_CHARS_IN_REQUEST)
            ));
        }
    }
    text.push_str(&guidance_section("Indicaciones de la persona para toda la tarea", &task.guidance));
    text.push_str(&guidance_section("Indicaciones de la persona para este paso", &step.guidance));
    text.push_str(&format!(
        "\n\nTe toca el paso {}: {}\n{}\nHacé solo este paso y respondé con su informe.",
        index + 1,
        step.title,
        step.detail.trim()
    ));
    text
}

/// The request of the review; `agents` and `workflows` as in
/// [`planner_request`], for the steps it asks to rework.
pub fn review_request(task: &AiTask, agents: &[RouterAgent], workflows: &[WorkflowSummary]) -> String {
    let mut text = format!(
        "[Tarea IA «{}» · Review]\nObjetivo:\n{}\n\nPlan:\n{}\n\nInformes de los pasos:\n{}",
        task.title,
        task.goal.trim(),
        plan_lines(task, None),
        done_reports(task)
    );
    let previous = task
        .reviews
        .iter()
        .map(|review| format!("- Revisión de la ronda {}: {} — {}", review.round + 1, if review.approved { "aprobada" } else { "rehacer" }, clipped(&review.feedback, 1_000)))
        .collect::<Vec<_>>();
    if !previous.is_empty() {
        text.push_str(&format!("\n\nRevisiones anteriores:\n{}", previous.join("\n")));
    }
    if let Some(request) = task.review_request.as_deref().filter(|request| !request.trim().is_empty()) {
        text.push_str(&format!("\n\nTe piden revisar especialmente:\n{}", request.trim()));
    }
    text.push_str(&guidance_section("Indicaciones de la persona para toda la tarea", &task.guidance));
    text.push_str("\n\nRevisá que el objetivo esté cumplido y respondé con el veredicto.");
    text.push_str(&agents_section(agents));
    text.push_str(&workflows_section(workflows));
    text
}

fn plan_lines(task: &AiTask, current: Option<usize>) -> String {
    task.steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let mark = if Some(index) == current { "← ahora".to_string() } else { step.status.label().to_lowercase() };
            let agent = step.agent.as_deref().map(|agent| format!(" [agente: {agent}]")).unwrap_or_default();
            let workflow = step.workflow.as_ref().map(|workflow| format!(" [workflow: {}]", workflow.name)).unwrap_or_default();
            format!("{}. {}{agent}{workflow} ({mark})", index + 1, step.title)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn done_reports(task: &AiTask) -> String {
    let mut used = 0;
    let mut lines = Vec::new();
    for (index, step) in task.steps.iter().enumerate() {
        let Some(report) = step.report.as_deref().filter(|_| step.status == StepStatus::Done) else { continue };
        let mut report = clipped(report, REPORT_CHARS_IN_REQUEST);
        if step.report.as_deref().is_some_and(|whole| whole.trim().chars().count() > REPORT_CHARS_IN_REQUEST) {
            report.push_str(&format!("\n(recortado: get_ai_task con step = {} trae el informe completo)", index + 1));
        }
        used += report.chars().count();
        if used > REPORTS_BUDGET_CHARS {
            lines.push("(los informes siguientes no entran; leé lo que necesites con herramientas)".to_string());
            break;
        }
        lines.push(format!("Paso {} · {}:\n{report}", index + 1, step.title));
    }
    lines.join("\n\n")
}

/// The steps of a planner's answer: its numbered lines (`1.`, `1)`,
/// `Paso 1:`), or its bullets when it numbered none. A planner that wrote no
/// step does not fail the task: the steps written in `goal` are the plan, or
/// the whole goal is one step named after it.
pub fn parse_plan(answer: &str, goal: &str) -> Vec<PlannedStep> {
    let steps = answer_steps(answer);
    if !steps.is_empty() {
        return steps;
    }
    let written = list_steps(goal);
    if !written.is_empty() {
        return written;
    }
    vec![PlannedStep { title: goal_title(goal), detail: clipped(goal, MAX_STEP_DETAIL_CHARS), agent: None, workflow: None }]
}

/// The steps a planner's answer wrote, none when it wrote no list (prose,
/// or only thinking): then [`plan_repair_request`] asks for them.
pub fn answer_steps(answer: &str) -> Vec<PlannedStep> {
    list_steps(answer)
}

/// Longest title of the step made from the goal when no plan has steps.
const GOAL_TITLE_CHARS: usize = 90;

/// The goal's first sentence, short, as the title of the one step a plan
/// without steps becomes; never a generic «Cumplir el objetivo» unless the
/// goal is empty.
fn goal_title(goal: &str) -> String {
    let first = goal.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let sentence = first.find(". ").map_or(first, |at| &first[..at]).trim_end_matches('.').trim();
    if sentence.is_empty() {
        return "Cumplir el objetivo".to_string();
    }
    clipped(sentence, GOAL_TITLE_CHARS)
}

/// The system prompt of the short call that turns a planner's answer
/// without a list into the plan's steps.
pub const PLAN_REPAIR_SYSTEM: &str = "Convertís la respuesta de un planificador en la lista de pasos de un plan. Respondé SOLO con este formato exacto, sin texto antes ni después:\nPASOS:\n1. Título corto y concreto del paso — qué hacer, sobre qué (rutas, nombres, ids) y cuándo está terminado\n2. …\nCada título dice la acción y su objeto (por ejemplo «Leer la reunión del 4/12 de las 13:01»), nunca algo genérico como «Cumplir el objetivo». Lo que hay que leer y entender va de a una fuente por paso. Usá los datos que la respuesta ya encontró; no inventes otros.";

/// The request of that call: the goal and what the planner answered.
pub fn plan_repair_request(goal: &str, answer: &str) -> String {
    let answer = answer.trim();
    let answer = if answer.is_empty() { "(no escribió nada)".to_string() } else { clipped(answer, 6_000) };
    format!("Objetivo de la tarea:\n{}\n\nRespuesta del planificador:\n{answer}", goal.trim())
}

fn list_steps(text: &str) -> Vec<PlannedStep> {
    let numbered = text.lines().filter_map(numbered_item).collect::<Vec<_>>();
    let items = if numbered.is_empty() {
        text.lines().filter_map(|line| line.trim().strip_prefix("- ").or_else(|| line.trim().strip_prefix("* "))).map(str::to_string).collect()
    } else {
        numbered
    };
    items.iter().map(|item| planned_step(item)).filter(|step| !step.title.is_empty()).take(MAX_STEPS).collect()
}

/// The text of a `1. …` or `1) …` line, also as a heading (`### 1. …`), in
/// bold (`**1.** …`) or written `Paso 1: …`.
fn numbered_item(line: &str) -> Option<String> {
    let line = line.trim().trim_start_matches(['#', '*', '_']).trim_start();
    let (line, named) = match line.get(..5) {
        Some(prefix) if prefix.eq_ignore_ascii_case("paso ") => (&line[5..], true),
        _ => (line, false),
    };
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 3 {
        return None;
    }
    let rest = line[digits..].trim_start_matches(['*', '_']);
    let rest = rest
        .strip_prefix('.')
        .or_else(|| rest.strip_prefix(')'))
        .or_else(|| if named { rest.strip_prefix(':').or_else(|| rest.trim_start().strip_prefix('—')).or_else(|| rest.strip_prefix(' ')) } else { None })?;
    let rest = rest.trim_start_matches(['*', '_']);
    let rest = rest.trim();
    (!rest.is_empty()).then(|| rest.to_string())
}

/// A step's title, detail and agent: the agent from its `[agente: x]` (or
/// `(agente: x)`), the rest split at the first « — », « – », «: » or « - ».
fn planned_step(item: &str) -> PlannedStep {
    let item = item.replace("**", "");
    let (item, workflow) = workflow_tag(&item);
    let (item, agent) = agent_tag(&item);
    let item = item.trim();
    let split = [" — ", " – ", ": ", " - "].iter().filter_map(|separator| item.find(separator).map(|at| (at, separator.len()))).min();
    let (title, detail) = match split {
        Some((at, length)) => (&item[..at], &item[at + length..]),
        None => (item, ""),
    };
    PlannedStep { title: clipped(title, MAX_STEP_TITLE_CHARS), detail: clipped(detail, MAX_STEP_DETAIL_CHARS), agent, workflow }
}

/// The item without its `[workflow: name {…}]` tag, and the workflow it
/// names with the inputs written (a JSON object, optional).
fn workflow_tag(item: &str) -> (String, Option<StepWorkflow>) {
    let lowered = item.to_lowercase();
    let Some(at) = lowered.find("[workflow:") else { return (item.to_string(), None) };
    let rest = &item[at + "[workflow:".len()..];
    let Some(end) = rest.rfind(']') else { return (item.to_string(), None) };
    let body = rest[..end].trim();
    let (name, inputs) = match body.find('{') {
        Some(brace) => (body[..brace].trim(), serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(body[brace..].trim()).unwrap_or_default()),
        None => (body, serde_json::Map::new()),
    };
    let name = name.trim_matches(['"', '\'', '`', '«', '»']).trim();
    let tail = rest[end + 1..].trim();
    let without = format!("{}{}", item[..at].trim_end(), if tail.is_empty() { String::new() } else { format!(" {tail}") });
    match crate::workflows::validate_name(name) {
        Ok(name) => (without, Some(StepWorkflow { name, inputs })),
        Err(_) => (without, None),
    }
}

/// The report of a step whose workflow Notia ran without the model.
pub fn workflow_step_report(view: &crate::workflows::run::RunView, output: Option<&serde_json::Map<String, serde_json::Value>>) -> String {
    use crate::workflows::run::RunStatus;
    let status = match view.status {
        RunStatus::Completed => "terminó bien".to_string(),
        RunStatus::Stopped => format!("se detuvo: {}", view.stop_reason.as_deref().unwrap_or("sin motivo")),
        _ => format!("falló: {}", view.error.as_deref().unwrap_or("sin detalle")),
    };
    let mut report = format!("Corrí el workflow {} sin el modelo (corrida {}): {status}.", view.workflow, view.id);
    if let Some(output) = output {
        let text = serde_json::to_string_pretty(&serde_json::Value::Object(output.clone())).unwrap_or_default();
        report.push_str(&format!("\n\nSalida:\n```json\n{}\n```", clipped(&text, 4_000)));
    }
    report
}

/// The item without its `[agente: x]` tag, and the `x` it names.
fn agent_tag(item: &str) -> (String, Option<String>) {
    for (open, close) in [('[', ']'), ('(', ')')] {
        for (at, _) in item.match_indices(open) {
            let rest = &item[at + open.len_utf8()..];
            let Some(name) = ["agente:", "agent:"].iter().find_map(|label| {
                rest.get(..label.len()).filter(|head| head.eq_ignore_ascii_case(label)).map(|_| &rest[label.len()..])
            }) else {
                continue;
            };
            let Some(end) = name.find(close) else { continue };
            let agent = name[..end].trim().trim_matches(['"', '\'', '`', '«', '»']).trim().to_string();
            let tail = &name[end + close.len_utf8()..];
            let without = format!("{}{}", item[..at].trim_end(), if tail.trim().is_empty() { String::new() } else { format!(" {}", tail.trim()) });
            return (without, Some(agent).filter(|agent| !agent.is_empty()));
        }
    }
    (item.to_string(), None)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Verdict,
    Comments,
    Steps,
    Result,
}

/// The section a heading line opens and what follows it on the line.
fn section_heading(line: &str) -> Option<(Section, String)> {
    let trimmed = line.trim().trim_start_matches(['#', '*', ' ']).replace("**", "");
    let (head, rest) = match trimmed.split_once(':') {
        Some((head, rest)) => (head.to_string(), rest.trim().to_string()),
        None => (trimmed.clone(), String::new()),
    };
    let section = match fold(head.trim()).as_str() {
        "veredicto" => Section::Verdict,
        "comentarios" | "comentario" => Section::Comments,
        "pasos" => Section::Steps,
        "resultado" => Section::Result,
        _ => return None,
    };
    Some((section, rest))
}

/// What a review answered. Without a verdict line, a rework is read from
/// «rehacer» in the text or from the steps it lists; otherwise it approves.
pub fn parse_review(answer: &str) -> ReviewOutcome {
    let mut sections: Vec<(Section, Vec<String>)> = Vec::new();
    let mut loose = Vec::new();
    for line in answer.lines() {
        match section_heading(line) {
            Some((section, rest)) => {
                sections.push((section, Vec::new()));
                if !rest.is_empty() {
                    sections.last_mut().expect("just pushed").1.push(rest);
                }
            }
            None => match sections.last_mut() {
                Some((_, lines)) => lines.push(line.to_string()),
                None => loose.push(line.to_string()),
            },
        }
    }
    let text = |wanted: Section| {
        sections.iter().filter(|(section, _)| *section == wanted).flat_map(|(_, lines)| lines.iter().cloned()).collect::<Vec<_>>().join("\n").trim().to_string()
    };
    let verdict = fold(&text(Section::Verdict));
    let steps = list_steps(&text(Section::Steps));
    let approved = if verdict.contains("aprob") {
        true
    } else if verdict.contains("rehac") || verdict.contains("rechaz") || verdict.contains("rework") {
        false
    } else {
        !(fold(answer).contains("rehacer") || !steps.is_empty())
    };
    let comments = text(Section::Comments);
    let feedback = if comments.is_empty() && sections.is_empty() { answer.trim().to_string() } else if comments.is_empty() { loose.join("\n").trim().to_string() } else { comments };
    ReviewOutcome { approved, feedback, steps: if approved { Vec::new() } else { steps }, result: text(Section::Result) }
}

/// The executor could not finish the step.
pub fn step_unfinished(report: &str) -> bool {
    fold(report.trim_start().trim_start_matches(['*', '#', ' '])).starts_with("no terminado")
}

/// The run of a step worked but the model wrote no report: the answer is
/// only the count of its actions, so the step has no deliverable.
pub fn step_without_report(answer: &str) -> bool {
    answer.trim_start().starts_with(crate::agent::WORK_SUMMARY_START)
}

/// Characters of a failed step's report the message quotes.
const MAX_FAILED_STEP_CHARS: usize = 300;

/// The message of a task that ended, for the channel it was asked in (its
/// Telegram chat, the chat of the app): its final state, how many steps it
/// did and, when it completed, the review's result, which is the report
/// itself when the goal asked for one (`phase_guidance` of the review).
/// Without a result, the report of its last step goes. When it did not
/// complete: why, the steps it did and the one that failed.
pub fn finished_message(task: &AiTask) -> String {
    let (done, total) = task.progress();
    let progress = match total {
        0 => String::new(),
        1 => format!(" · {done} de 1 paso hecho"),
        _ => format!(" · {done} de {total} pasos hechos"),
    };
    if task.status == super::AiTaskStatus::Completed {
        let last_report = task.steps.iter().rev().filter(|step| step.status == StepStatus::Done).find_map(|step| step.report.as_deref());
        let result = task.result.as_deref().or(last_report).map(str::trim).filter(|text| !text.is_empty()).unwrap_or("La revisión aprobó el trabajo.");
        return format!("**Terminé la tarea «{}»**{progress}.\n\n{result}", task.title);
    }
    let ended = match task.status {
        super::AiTaskStatus::Failed => "falló".to_string(),
        super::AiTaskStatus::Interrupted => "se interrumpió".to_string(),
        super::AiTaskStatus::Cancelled => "se canceló".to_string(),
        other => format!("quedó {}", other.label().to_lowercase()),
    };
    let mut text = format!("**La tarea «{}» {ended}**{progress}.", task.title);
    if let Some(error) = task.error.as_deref().map(str::trim).filter(|error| !error.is_empty()) {
        text.push_str(&format!("\n\n**Motivo:** {error}"));
    }
    let worked = task.steps.iter().filter(|step| matches!(step.status, StepStatus::Done | StepStatus::Failed)).collect::<Vec<_>>();
    if !worked.is_empty() {
        text.push_str("\n\n**Hasta dónde llegó:**");
        for step in worked {
            match step.status {
                StepStatus::Failed => {
                    let why = step.report.as_deref().map(|report| clipped(report, MAX_FAILED_STEP_CHARS)).filter(|report| !report.is_empty());
                    text.push_str(&format!("\n- ✗ {}{}", step.title, why.map(|why| format!(": {why}")).unwrap_or_default()));
                }
                _ => text.push_str(&format!("\n- ✓ {}", step.title)),
            }
        }
    }
    let missing = total.saturating_sub(task.steps.iter().filter(|step| matches!(step.status, StepStatus::Done | StepStatus::Failed)).count());
    if missing > 0 {
        text.push_str(&format!("\n\nFaltaron {missing} {}.", if missing == 1 { "paso" } else { "pasos" }));
    }
    text.push_str("\n\nLa podés reanudar desde Notia → Tareas IA o pidiéndomelo.");
    text
}

/// The Telegram message that asks for an approval.
pub fn approval_message(task: &AiTask, approval: &super::AiTaskApproval) -> String {
    let what = match approval.kind {
        super::ApprovalKind::Confirmation => "necesita tu confirmación",
        super::ApprovalKind::Plan => "necesita que apruebes un plan",
        super::ApprovalKind::Clarification => "tiene una pregunta",
    };
    let mut text = format!("**Tarea «{}» · {}:** {what}\n\n{}", task.title, approval.phase.label(), approval.title.trim());
    if !approval.detail.trim().is_empty() {
        text.push_str(&format!("\n\n{}", clipped(&approval.detail, 2_500)));
    }
    text.push_str(match approval.kind {
        super::ApprovalKind::Clarification if approval.options.is_empty() => {
            "\n\nRespondé a este mensaje (Responder) o desde Notia → Tareas IA."
        }
        super::ApprovalKind::Clarification => "\n\nElegí una opción o respondé a este mensaje con otra respuesta.",
        _ => "\n\nPara pedir otra cosa en lugar de esto, respondé a este mensaje (Responder).",
    });
    text
}
