use super::prompts::{answer_steps, executor_request, parse_plan, parse_review, phase_guidance, review_request, step_unfinished, step_without_report};
use super::tools::{list_view, new_task, resolve_task};
use super::workflow::workflow_mermaid;
use super::*;

fn task() -> AiTask {
    AiTask::new("t1".into(), "Ordenar la wiki", "Reordenar el índice del curso y encadenar nextPage/previousPage.", AiTaskOrigin::Telegram, Some(7), false, 1_000)
}

fn done(task: &mut AiTask, index: usize, report: &str) {
    task.steps[index].status = StepStatus::Done;
    task.steps[index].report = Some(report.to_string());
}

#[test]
fn the_plan_is_read_from_numbered_lines_or_bullets() {
    let steps = parse_plan("PASOS:\n1. Leer el índice — abrir Cursos/Indice.md\n2) **Reordenar** las etapas: mover la etapa 4\n3. Encadenar\n\nListo.", "");
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0], PlannedStep { title: "Leer el índice".into(), detail: "abrir Cursos/Indice.md".into(), agent: None, workflow: None });
    assert_eq!(steps[1], PlannedStep { title: "Reordenar las etapas".into(), detail: "mover la etapa 4".into(), agent: None, workflow: None });
    assert_eq!(steps[2].detail, "");
    let bullets = parse_plan("- Buscar - en la biblioteca\n- Escribir", "");
    assert_eq!(bullets.len(), 2);
    // A planner without steps does not fail the task: the goal's own steps,
    // or the whole goal as one step.
    let written = parse_plan("No sé cómo hacerlo.", "Trámite:\n1. Pedir la clave\n2. Avisar");
    assert_eq!(written.iter().map(|step| step.title.as_str()).collect::<Vec<_>>(), ["Pedir la clave", "Avisar"]);
    let whole = parse_plan("", "Recuperar la contraseña de Swiss Medical.");
    assert_eq!(whole, vec![PlannedStep { title: "Recuperar la contraseña de Swiss Medical".into(), detail: "Recuperar la contraseña de Swiss Medical.".into(), agent: None, workflow: None }]);
    // The step made from a long goal takes its first sentence, short.
    let long = parse_plan("", "Revisar las últimas reuniones grabadas que tengan hablantes sin catalogar y asignarles el nombre según lo hablado. Se debe identificar quién dijo qué.");
    assert_eq!(long[0].title.chars().count(), 90);
    assert!(long[0].title.starts_with("Revisar las últimas reuniones grabadas"));
    assert_eq!(parse_plan("", " ")[0].title, "Cumplir el objetivo");
    // Headings, bold numbers and «Paso N:» are steps too.
    let written = parse_plan("### 1. Leer la reunión de las 13:01\n**2.** Nombrar a los hablantes — con rename\nPaso 3: Avisar", "");
    assert_eq!(written.iter().map(|step| step.title.as_str()).collect::<Vec<_>>(), ["Leer la reunión de las 13:01", "Nombrar a los hablantes", "Avisar"]);
    assert!(answer_steps("Revisé las reuniones y conviene nombrar a los hablantes.").is_empty());
    let many = (1..=40).map(|index| format!("{index}. Paso {index}")).collect::<Vec<_>>().join("\n");
    assert_eq!(parse_plan(&many, "").len(), MAX_STEPS);
}

#[test]
fn the_review_verdict_steps_and_result_are_read() {
    let approved = parse_review("VEREDICTO: Aprobada\nCOMENTARIOS:\nTodo encadenado.\nRESULTADO:\nEl índice quedó en 8 etapas.");
    assert!(approved.approved && approved.steps.is_empty());
    assert_eq!(approved.feedback, "Todo encadenado.");
    assert_eq!(approved.result, "El índice quedó en 8 etapas.");

    let rework = parse_review("**Veredicto:** rehacer\nComentarios: faltan 3 documentos\nPASOS:\n1. Encadenar Return — poner nextPage\n2. Revisar Datos.md");
    assert!(!rework.approved);
    assert_eq!(rework.feedback, "faltan 3 documentos");
    assert_eq!(rework.steps.len(), 2);

    // Without a verdict line: «rehacer» in the text asks for more work.
    assert!(!parse_review("Hay que rehacer el paso 2.").approved);
    let loose = parse_review("Quedó bien.");
    assert!(loose.approved && loose.feedback == "Quedó bien.");
}

#[test]
fn the_task_plans_runs_each_step_and_reviews_until_approved() {
    let mut task = task();
    assert_eq!(task.next_work(), NextWork::Plan);
    task.set_plan(parse_plan("1. A\n2. B", ""));
    assert_eq!(task.steps.iter().map(|step| step.id.as_str()).collect::<Vec<_>>(), ["s1", "s2"]);
    assert_eq!(task.next_work(), NextWork::Execute(0));
    done(&mut task, 0, "Hice A.");
    assert_eq!(task.next_work(), NextWork::Execute(1));
    done(&mut task, 1, "Hice B.");
    assert_eq!(task.next_work(), NextWork::Review);

    let effect = task.apply_review(parse_review("VEREDICTO: rehacer\nCOMENTARIOS: falta C\nPASOS:\n1. C"), 2_000);
    assert_eq!(effect, ReviewEffect::Rework);
    assert_eq!((task.steps[2].id.as_str(), task.steps[2].round), ("s3", 1));
    assert_eq!(task.next_work(), NextWork::Execute(2));
    let request = executor_request(&task, 2);
    assert!(request.contains("La revisión pidió rehacer:\nfalta C") && request.contains("Hice A.") && request.contains("paso 3 de 3"), "{request}");
    done(&mut task, 2, "Hice C.");
    assert_eq!(task.next_work(), NextWork::Review);
    assert_eq!(task.apply_review(parse_review("VEREDICTO: aprobada\nRESULTADO: A, B y C."), 3_000), ReviewEffect::Approved);
    assert_eq!(task.result.as_deref(), Some("A, B y C."));
    assert_eq!(task.next_work(), NextWork::Done);

    // Another review asked by the agent runs once more.
    task.review_request = Some("Mirá el paso 2".into());
    assert_eq!(task.next_work(), NextWork::Review);
    assert!(review_request(&task, &[], &[]).contains("Te piden revisar especialmente:\nMirá el paso 2"));
}

#[test]
fn a_corrected_goal_keeps_the_steps_done_and_plans_what_is_missing() {
    let mut task = task();
    task.set_plan(parse_plan("1. A\n2. B\n3. C", ""));
    done(&mut task, 0, "Hice A.");
    task.steps[1].status = StepStatus::Waiting;
    task.status = AiTaskStatus::Waiting;
    task.apply_review(parse_review("VEREDICTO: aprobada"), 1);
    task.replan(Some("Nuevo objetivo con la URL."), false);
    assert_eq!((task.goal.as_str(), task.status, task.steps.len()), ("Nuevo objetivo con la URL.", AiTaskStatus::Planning, 1));
    assert_eq!(task.next_work(), NextWork::Plan);
    let request = super::prompts::planner_request(&task, &[], &[]);
    assert!(request.contains("Nuevo objetivo con la URL.") && request.contains("Hice A.") && request.contains("solo los pasos que faltan"), "{request}");
    task.set_plan(parse_plan("1. D", ""));
    assert_eq!(task.steps.iter().map(|step| (step.id.as_str(), step.round)).collect::<Vec<_>>(), [("s1", 0), ("s2", 1)]);
    assert_eq!(task.next_work(), NextWork::Execute(1));
    done(&mut task, 1, "Hice D.");
    assert_eq!(task.next_work(), NextWork::Review, "the old approval does not cover the new steps");

    task.replan(None, true);
    assert!(task.steps.is_empty() && task.reviews.is_empty() && !task.replan);
    assert_eq!(task.goal, "Nuevo objetivo con la URL.");
    assert!(super::prompts::planner_request(&task, &[], &[]).contains("Armá el plan de pasos"));
}

#[test]
fn a_rework_without_steps_adds_one_and_too_many_reworks_stop() {
    let mut task = task();
    task.set_plan(vec![PlannedStep { title: "A".into(), detail: String::new(), agent: None, workflow: None }]);
    done(&mut task, 0, "ok");
    assert_eq!(task.apply_review(parse_review("VEREDICTO: rehacer\nCOMENTARIOS: mal formato"), 1), ReviewEffect::Rework);
    assert_eq!(task.steps[1].title, "Corregir lo que pidió la revisión");
    assert_eq!(task.steps[1].detail, "mal formato");
    for round in 1..MAX_REWORK_REVIEWS {
        let last = task.steps.len() - 1;
        done(&mut task, last, "ok");
        let effect = task.apply_review(parse_review("VEREDICTO: rehacer"), round as i64);
        assert_eq!(effect, if round + 1 == MAX_REWORK_REVIEWS { ReviewEffect::Exhausted } else { ReviewEffect::Rework });
    }
}

#[test]
fn the_workflow_draws_every_phase_with_its_state() {
    let mut task = task();
    assert!(workflow_mermaid(&task).contains("class plan running"));
    task.set_plan(parse_plan("1. Leer \"índice\"\n2. B", ""));
    task.status = AiTaskStatus::Running;
    task.phase = Some(AiTaskPhase::Executor);
    done(&mut task, 0, "ok");
    task.steps[1].status = StepStatus::Running;
    task.status = AiTaskStatus::AwaitingApproval;
    let graph = workflow_mermaid(&task);
    assert!(graph.starts_with("flowchart TD"));
    assert!(graph.contains("s1[\"1. Leer #quot;índice#quot;\"]") && graph.contains("plan --> s1") && graph.contains("s1 --> s2"));
    assert!(graph.contains("class s2 waiting") && graph.contains("class start,plan,s1 done"), "{graph}");

    done(&mut task, 1, "ok");
    task.apply_review(parse_review("VEREDICTO: rehacer\nPASOS:\n1. C"), 5);
    done(&mut task, 2, "ok");
    task.apply_review(parse_review("VEREDICTO: aprobada"), 6);
    task.status = AiTaskStatus::Completed;
    let graph = workflow_mermaid(&task);
    assert!(graph.contains("r1{\"Review 1\"}") && graph.contains("s2 --> r1") && graph.contains("r1 -->|rehacer| s3"), "{graph}");
    assert!(graph.contains("r2 -->|aprobada| fin") && graph.contains("fin([\"Resultado\"])"), "{graph}");
    assert!(graph.contains("class r1 rework"));
}

#[test]
fn tools_read_their_arguments_and_find_tasks() {
    assert!(new_task(&serde_json::json!({ "title": "x" })).unwrap_err().message.contains("goal"));
    let created = new_task(&serde_json::json!({ "title": " Ordenar ", "goal": "Todo" })).expect("task");
    assert_eq!(created.title, "Ordenar");
    let tasks = vec![task(), AiTask { id: "t2".into(), title: "Otra".into(), ..task() }];
    assert_eq!(resolve_task(&tasks, &serde_json::json!({ "task": "ORDENAR LA WIKI" })).expect("by title").id, "t1");
    assert_eq!(resolve_task(&tasks, &serde_json::json!({ "task": "t2" })).expect("by id").id, "t2");
    assert!(resolve_task(&tasks, &serde_json::json!({ "task": "nada" })).is_err());
    assert_eq!(list_view(&tasks)["tasks"].as_array().map(Vec::len), Some(2));
}

#[test]
fn each_phase_gets_its_format_and_reports_are_read() {
    assert!(phase_guidance(AiTaskPhase::Planner).contains("PASOS:"));
    assert!(phase_guidance(AiTaskPhase::Review).contains("VEREDICTO: aprobada | rehacer"));
    assert!(phase_guidance(AiTaskPhase::Executor).contains("NO TERMINADO:"));
    assert!(step_unfinished("**NO TERMINADO:** falta el permiso"));
    assert!(!step_unfinished("Terminé el paso."));
    assert!(step_without_report("No llegué a redactar la respuesta, pero esto es lo que pasó con el pedido:\n\n- Consultando tus finanzas: listo."));
    assert!(!step_without_report("Informe: concilié 14 movimientos."));
    assert_eq!(AiTaskStatus::from_id("awaiting-approval"), Some(AiTaskStatus::AwaitingApproval));
    assert!(AiTaskPhase::ALL.iter().all(|phase| phase.default_prompt().starts_with('#')));
}

#[test]
fn the_thinking_of_a_run_joins_its_fragments_round_by_round() {
    use crate::events::BackendEvent;
    use crate::protocol::BackendEventEnvelope;
    let mut task = task();
    task.set_plan(vec![PlannedStep { title: "Leer".into(), detail: String::new(), agent: None, workflow: None }, PlannedStep { title: "Escribir".into(), detail: String::new(), agent: None, workflow: None }]);
    let step_id = task.steps[1].id.clone();
    let event = |sequence: u64, event: BackendEvent| BackendEventEnvelope {
        protocol_version: Default::default(),
        request_id: "ai-task-1".into(),
        sequence,
        event,
    };
    let thinking_of = |summary: &str| BackendEvent::ThinkingSummary { request_id: "ai-task-1".into(), summary: summary.into() };
    let events = vec![
        event(1, BackendEvent::RoundStarted { request_id: "ai-task-1".into(), round: 1 }),
        event(2, thinking_of("Leo el ")),
        event(3, thinking_of("índice.")),
        event(4, BackendEvent::AssistantDelta { request_id: "ai-task-1".into(), delta: "no".into() }),
        event(5, BackendEvent::RoundStarted { request_id: "ai-task-1".into(), round: 2 }),
        event(6, thinking_of("Ahora escribo.")),
    ];
    let view = views::thinking(&task, "ai-task-1", AiTaskPhase::Executor, Some(step_id.clone()), &events);
    assert_eq!(view.text, "Leo el índice.

Ahora escribo.");
    assert_eq!((view.sequence, view.label.as_str(), view.step_id), (6, "Ejecutor · paso 2 · pensando", Some(step_id)));
    let long = "a".repeat(views::MAX_THINKING_CHARS + 50);
    let view = views::thinking(&task, "ai-task-1", AiTaskPhase::Planner, None, &[event(1, thinking_of(&long))]);
    assert_eq!(view.text.chars().count(), views::MAX_THINKING_CHARS);
    assert!(view.text.starts_with('…'));
    assert_eq!(view.label, "Planificador · pensando");
}

fn zone() -> jiff::tz::TimeZone {
    jiff::tz::TimeZone::fixed(jiff::tz::offset(-3))
}

#[test]
fn a_wait_is_read_from_the_tool_and_refuses_what_cannot_wait() {
    use super::waits::{wait_request, WaitFor, MAIL_POLL_MS};
    use serde_json::json;
    let accounts = vec!["yo@gmail.com".to_string()];
    let now = 1_000_000;
    let mail = wait_request(&json!({ "reason": "Respuesta de soporte", "kind": "mail", "threadId": "t-9" }), "s2", &accounts, &zone(), now).expect("mail");
    assert_eq!(mail.wait_for, WaitFor::Mail { account: "yo@gmail.com".into(), thread_id: Some("t-9".into()), query: None });
    assert_eq!((mail.wake_at_ms, mail.deadline_ms), (now + MAIL_POLL_MS, now + 72 * 3_600_000));
    let whatsapp = wait_request(&serde_json::json!({ "reason": "Respuesta de Movistar", "kind": "whatsapp", "chat": "Movistar" }), "s1", &[], &zone(), now).expect("whatsapp");
    assert_eq!(whatsapp.wait_for, WaitFor::WhatsApp { chat: "Movistar".into(), name: String::new(), since_ms: now });
    assert_eq!(whatsapp.wake_at_ms, now + super::waits::WHATSAPP_POLL_MS);
    assert_eq!(super::waits::poll_ms(&whatsapp.wait_for), 60_000);
    // A message that arrives makes the adapter look before the next poll.
    assert_eq!(super::waits::due(&whatsapp, &zone(), now + 1), super::waits::Due::LookAtWhatsApp);
    assert_eq!(super::waits::due(&mail, &zone(), now + 1), super::waits::Due::NotYet);
    assert!(wait_request(&serde_json::json!({ "reason": "x", "kind": "whatsapp" }), "s1", &[], &zone(), now).is_err());
    let saved = serde_json::to_value(&whatsapp.wait_for).expect("json");
    assert_eq!(saved["kind"], "whatsapp");
    assert_eq!(saved["sinceMs"], now);
    let error = |arguments: serde_json::Value, accounts: &[String]| wait_request(&arguments, "s2", accounts, &zone(), now).expect_err("refused").message;
    assert!(error(json!({ "reason": "x", "kind": "mail" }), &accounts).contains("threadId"));
    assert!(error(json!({ "reason": "x", "kind": "mail", "query": "from:a" }), &[]).contains("No hay cuentas"));
    let two = vec!["a@x.com".to_string(), "b@x.com".to_string()];
    assert!(error(json!({ "reason": "x", "kind": "mail", "query": "from:a" }), &two).contains("Falta account"));
    assert!(error(json!({ "reason": "x", "kind": "mail", "query": "from:a", "account": "c@x.com" }), &two).contains("no está conectada"));
    assert!(error(json!({ "reason": "x", "kind": "check", "checkEveryMinutes": 2 }), &accounts).contains("al menos 10"));
    assert!(error(json!({ "reason": "x", "kind": "time", "until": "1969-12-31T00:00" }), &accounts).contains("ya pasó"));
    assert!(error(json!({ "reason": "x", "kind": "mail", "query": "q", "maxWaitHours": 9999 }), &accounts).contains("30 días"));
    assert!(error(json!({ "reason": "x", "kind": "pronto" }), &accounts).contains("no existe"));

    // A local moment is read in the library's zone.
    let today = "2026-11-02T12:00:00Z".parse::<jiff::Timestamp>().expect("today").as_millisecond();
    let time = wait_request(&json!({ "reason": "Que abra la oficina", "kind": "time", "until": "2026-11-03 10:00" }), "s2", &accounts, &zone(), today).expect("time");
    let expected = "2026-11-03T13:00:00Z".parse::<jiff::Timestamp>().expect("utc").as_millisecond();
    assert_eq!((time.wake_at_ms, time.deadline_ms), (expected, expected));
    let check = wait_request(&json!({ "reason": "Que muevan el ticket", "kind": "check", "checkEveryMinutes": 30, "maxWaitHours": 1 }), "s2", &accounts, &zone(), now).expect("check");
    assert_eq!((check.wake_at_ms, check.deadline_ms), (now + 30 * 60_000, now + 3_600_000));
}

#[test]
fn a_waiting_step_wakes_with_what_happened_and_the_executor_reads_it() {
    use super::waits::{begin_wait, due, mail_note, new_messages, wait_request, wake, Due};
    use serde_json::json;
    let mut task = task();
    task.set_plan(parse_plan("1. Pedir acceso a soporte\n2. Avisar", ""));
    let now: i64 = 5_000_000;
    let wait = wait_request(&json!({ "reason": "Respuesta de soporte", "kind": "mail", "threadId": "t-9" }), "s1", &["yo@gmail.com".to_string()], &zone(), now).expect("wait");
    task.wait = Some(wait.clone());
    begin_wait(&mut task, 0, "Mandé el pedido de acceso a soporte@empresa.com.");
    assert_eq!((task.status, task.steps[0].status, task.phase), (AiTaskStatus::Waiting, StepStatus::Waiting, None));
    assert!(task.status.is_active() && task.status.is_resumable());
    assert_eq!(task.next_work(), NextWork::Execute(0));

    assert_eq!(due(&wait, &zone(), now + 1_000), Due::NotYet);
    assert_eq!(due(&wait, &zone(), wait.wake_at_ms), Due::LookAtMail);
    // Only what arrived after the wait began and was not sent by the account.
    let at = |offset: i64| (now + offset).to_string();
    let messages = vec![
        json!({ "id": "m1", "internalDate": at(-1), "labelIds": ["INBOX"] }),
        json!({ "id": "m2", "internalDate": at(10), "labelIds": ["SENT"] }),
        json!({ "id": "m3", "internalDate": at(20), "labelIds": ["INBOX", "UNREAD"] }),
    ];
    let new = new_messages(&messages, now);
    assert_eq!(new.iter().map(|message| message["id"].as_str().unwrap_or_default()).collect::<Vec<_>>(), ["m3"]);
    let note = mail_note("yo@gmail.com", &[json!({ "id": "m3", "threadId": "t-9", "from": "Soporte", "subject": "Re: acceso", "date": "hoy", "snippet": "Ya tenés acceso" })]);
    assert!(note.contains("id m3") && note.contains("read_gmail_message"), "{note}");

    wake(&mut task, &note);
    assert_eq!((task.status, task.steps[0].status, task.wait.is_none()), (AiTaskStatus::Running, StepStatus::Pending, true));
    let request = executor_request(&task, 0);
    assert!(request.contains("Mandé el pedido de acceso"), "{request}");
    assert!(request.contains("Esperabas: Respuesta de soporte") && request.contains("Ya tenés acceso"), "{request}");
}

#[test]
fn a_time_or_check_wait_wakes_on_its_own_and_at_the_deadline() {
    use super::waits::{due, wait_request, Due};
    use serde_json::json;
    let now = 1_000_000;
    let accounts = Vec::new();
    let time = wait_request(&json!({ "reason": "Mañana", "kind": "time", "afterMinutes": 5 }), "s1", &accounts, &zone(), now).expect("time");
    assert!(matches!(due(&time, &zone(), now + 5 * 60_000), Due::Wake(note) if note.contains("Llegó el momento")));
    let check = wait_request(&json!({ "reason": "Ticket", "kind": "check", "checkEveryMinutes": 10, "maxWaitHours": 1 }), "s1", &accounts, &zone(), now).expect("check");
    assert!(matches!(due(&check, &zone(), now + 10 * 60_000), Due::Wake(note) if note.contains("Control de la espera")));
    assert!(matches!(due(&check, &zone(), now + 3_600_000), Due::Wake(note) if note.contains("Se cumplió el plazo")));
}

#[test]
fn only_the_executor_of_a_task_may_wait() {
    use super::tools::{phase_tools, without_task_wait};
    let tool = |name: &str| crate::ToolDefinition {
        name: name.into(),
        description: String::new(),
        input_schema: serde_json::json!({ "type": "object" }),
        scopes: Vec::new(),
        read_only: true,
        requires_confirmation: false,
    };
    let names = |tools: Vec<crate::ToolDefinition>| tools.into_iter().map(|tool| tool.name).collect::<Vec<_>>();
    let all = || vec![tool("wait_ai_task"), tool("get_ai_task")];
    assert_eq!(names(phase_tools(all(), AiTaskPhase::Executor, true)), ["wait_ai_task", "get_ai_task"]);
    assert_eq!(names(phase_tools(all(), AiTaskPhase::Planner, true)), ["get_ai_task"]);
    assert_eq!(names(phase_tools(all(), AiTaskPhase::Review, true)), ["get_ai_task"]);
    assert_eq!(names(without_task_wait(all())), ["get_ai_task"]);
    // The planner and the review keep running scripts (only read-only ones).
    let script = crate::ToolDefinition { read_only: false, ..tool("run_agent_script") };
    let with_script = || vec![tool("get_ai_task"), script.clone(), crate::ToolDefinition { read_only: false, ..tool("save_agent_script") }];
    assert_eq!(names(phase_tools(with_script(), AiTaskPhase::Review, true)), ["get_ai_task", "run_agent_script"]);
}

#[test]
fn the_panel_says_what_a_waiting_task_waits_for() {
    use super::waits::{begin_wait, wait_request};
    use serde_json::json;
    let mut task = task();
    task.set_plan(parse_plan("1. Pedir acceso\n2. Avisar", ""));
    let now = 1_000_000;
    task.wait = Some(wait_request(&json!({ "reason": "Respuesta de soporte", "kind": "check", "checkEveryMinutes": 120 }), "s1", &[], &zone(), now).expect("wait"));
    begin_wait(&mut task, 0, "Pedí el acceso.");
    let detail = views::detail(&task, &zone(), now);
    let wait = detail.wait.expect("wait view");
    assert_eq!((wait.reason.as_str(), wait.kind_label.as_str()), ("Respuesta de soporte", "Controla cada 2 horas"));
    assert_eq!(detail.card.phase_label, "Paso 1 de 2 · Respuesta de soporte");
    assert_eq!((detail.resume_label.as_str(), detail.expires_label.as_str()), ("Seguir sin esperar", "No se borra mientras espera"));
    assert_eq!(detail.steps[0].notes, ["Pedí el acceso."]);
    assert!(workflow::workflow_mermaid(&task).contains("waiting"));
}

#[test]
fn a_step_can_name_the_agent_that_works_it() {
    use crate::tool_routing::RouterAgent;
    let agents = step_agents(vec![
        RouterAgent::from_source("default.md", ""),
        RouterAgent::from_source("contador.md", "---\ndescription: Lleva las finanzas\n---\n# Contador"),
        RouterAgent::from_source("ejecutor.md", "# Ejecutor"),
        RouterAgent::from_source("planificador.md", "# Planificador"),
        RouterAgent::from_source("review.md", "# Review"),
    ]);
    assert_eq!(agents.iter().map(|agent| agent.file_name.as_str()).collect::<Vec<_>>(), ["default.md", "contador.md"]);

    let request = super::prompts::planner_request(&task(), &agents, &[]);
    assert!(request.contains("- contador.md: Lleva las finanzas"));
    assert!(request.contains("[agente: archivo.md]"));
    assert!(!super::prompts::planner_request(&task(), &[], &[]).contains("[agente:"));

    let mut steps = parse_plan(
        "PASOS:\n1. Leer los gastos — del mes\n2. Cargar los gastos — en Finanzas [agente: Contador]\n3. Avisar (agente: chef.md)\n4. Ordenar [Agent: contador.md] la carpeta",
        "",
    );
    assert_eq!(steps[1].agent.as_deref(), Some("Contador"));
    assert_eq!((steps[1].title.as_str(), steps[1].detail.as_str()), ("Cargar los gastos", "en Finanzas"));
    assert_eq!((steps[2].title.as_str(), steps[2].agent.as_deref()), ("Avisar", Some("chef.md")));
    assert_eq!(steps[3].title, "Ordenar la carpeta");
    resolve_agents(&mut steps, &agents);
    // Only an offered agent stays, written as its file name.
    assert_eq!(steps.iter().map(|step| step.agent.as_deref()).collect::<Vec<_>>(), [None, Some("contador.md"), None, Some("contador.md")]);

    let mut task = task();
    task.set_plan(steps);
    assert_eq!(AiTaskPhase::Executor.run_prompt_file(Some(&task.steps[1])), "contador.md");
    assert_eq!(AiTaskPhase::Executor.run_prompt_file(Some(&task.steps[0])), "ejecutor.md");
    assert_eq!(AiTaskPhase::Planner.run_prompt_file(None), "planificador.md");
    assert!(executor_request(&task, 0).contains("2. Cargar los gastos [agente: contador.md] (pendiente)"));
    assert_eq!(views::detail(&task, &zone(), 1_000).steps[1].agent_label.as_deref(), Some("contador"));
    // A step without an agent is stored as before.
    let stored = serde_json::to_value(&task.steps[0]).expect("json");
    assert!(stored.get("agent").is_none());
}

#[test]
fn the_tools_show_the_current_step_and_a_whole_report_on_request() {
    let mut task = task();
    task.set_plan(parse_plan("1. Leer\n2. Escribir [agente: contador.md]\n3. Avisar", ""));
    let long = "x".repeat(5_000);
    done(&mut task, 0, &long);
    let list = list_view(std::slice::from_ref(&task));
    assert_eq!(list["tasks"][0]["currentStep"], "2 de 3 · Escribir");
    let clipped = super::tools::detail_view(&task, None);
    assert_eq!(clipped["currentStep"], "2 de 3 · Escribir");
    assert_eq!(clipped["progress"], "1/3");
    assert!(clipped["steps"][0]["report"].as_str().expect("report").chars().count() <= 3_000);
    assert_eq!(clipped["steps"][0]["reportChars"], 5_000);
    assert_eq!(clipped["steps"][1]["agent"], "contador.md");
    let whole = super::tools::detail_view(&task, super::tools::wanted_step(&serde_json::json!({ "step": 1 })));
    assert_eq!(whole["steps"][0]["report"].as_str().expect("report").len(), 5_000);
    // The next steps are told where the rest of a long report is.
    assert!(executor_request(&task, 1).contains("(recortado: get_ai_task con step = 1 trae el informe completo)"));
    // A report longer than the limit says it was cut.
    let cut = clipped_report(&"y".repeat(MAX_REPORT_CHARS + 10));
    assert!(cut.ends_with(&format!("[Informe recortado: se guardaron {MAX_REPORT_CHARS} de {} caracteres.]", MAX_REPORT_CHARS + 10)));
    assert!(cut.chars().count() <= MAX_REPORT_CHARS);
}

#[test]
fn a_paused_task_goes_on_from_the_same_step_and_its_next_run_checks_what_was_done() {
    let mut task = task();
    task.set_plan(parse_plan("1. A\n2. B\n3. C", ""));
    done(&mut task, 0, "Hice A.");
    task.status = AiTaskStatus::Running;
    task.phase = Some(AiTaskPhase::Executor);
    task.steps[1].status = StepStatus::Running;
    task.pause();
    assert_eq!(task.status, AiTaskStatus::Paused);
    assert!(task.status.is_resumable() && !task.status.is_pausable() && !task.status.is_active());
    assert_eq!(task.steps[1].status, StepStatus::Pending);
    assert_eq!(task.next_work(), NextWork::Execute(1));
    // Pausing twice keeps one note; the next run reads it.
    task.steps[1].status = StepStatus::Running;
    task.pause();
    assert_eq!(task.steps[1].notes, vec![PAUSED_STEP_NOTE.to_string()]);
    assert!(executor_request(&task, 1).contains(PAUSED_STEP_NOTE));
    assert!(views::detail(&task, &jiff::tz::TimeZone::UTC, 2_000).card.phase_label.contains("Pausada en el paso 2"));
    // The workflow marks where it stopped.
    assert!(workflow_mermaid(&task).contains("class s2 paused"));
}

#[test]
fn a_step_marked_to_pause_stops_the_task_once() {
    let mut task = task();
    task.set_plan(parse_plan("1. A\n2. B", ""));
    done(&mut task, 0, "Hice A.");
    assert!(task.set_pause_before("s1", true).is_err(), "a step done is not reached again");
    assert!(task.set_pause_before("s9", true).is_err());
    task.set_pause_before("s2", true).expect("mark");
    assert!(workflow_mermaid(&task).contains("⏸ 2. B"));
    assert!(task.take_pause_before(1));
    assert!(!task.take_pause_before(1), "resumed, it goes on");
}

#[test]
fn editing_a_step_changes_its_request_and_a_step_done_is_worked_again() {
    let mut task = task();
    task.set_plan(parse_plan("1. A — hacer A\n2. B", ""));
    done(&mut task, 0, "Hice A con la planilla vieja.");
    assert!(task.edit_step("s1", None, None).is_err());
    task.edit_step("s1", None, Some("Hacer A con la planilla de 2026")).expect("edit");
    assert_eq!(task.steps[0].status, StepStatus::Pending);
    assert_eq!(task.next_work(), NextWork::Execute(0));
    let request = executor_request(&task, 0);
    assert!(request.contains("Hacer A con la planilla de 2026"));
    // What the step did before is still there, so it is not repeated blindly.
    assert!(request.contains("Hice A con la planilla vieja."));
}

#[test]
fn the_person_guidance_reaches_every_run_that_needs_it() {
    let mut task = task();
    task.set_plan(parse_plan("1. A\n2. B", ""));
    task.add_guidance(None, "Escribí en castellano rioplatense.").expect("task");
    task.add_guidance(Some("s2"), "Usá la planilla de 2026.").expect("step");
    assert!(task.add_guidance(Some("s2"), "   ").is_err());
    assert!(task.add_guidance(Some("s2"), &"x".repeat(MAX_GUIDANCE_CHARS + 1)).is_err());
    let first = executor_request(&task, 0);
    assert!(first.contains("Escribí en castellano rioplatense.") && !first.contains("planilla de 2026"));
    let second = executor_request(&task, 1);
    assert!(second.contains("Escribí en castellano rioplatense.") && second.contains("Usá la planilla de 2026."));
    assert!(review_request(&task, &[], &[]).contains("Escribí en castellano rioplatense."));
    for index in 0..MAX_GUIDANCE {
        task.add_guidance(Some("s1"), &format!("indicación {index}")).expect("add");
    }
    task.add_guidance(Some("s1"), "la última").expect("add");
    assert_eq!(task.steps[0].guidance.len(), MAX_GUIDANCE);
    assert_eq!(task.steps[0].guidance.first().map(String::as_str), Some("indicación 1"));
}

#[test]
fn the_side_chat_reads_the_tapped_part_and_refuses_another_task_node() {
    use super::chat::{chat_context, focus_label, focus_node, FocusNode};
    let mut task = task();
    task.set_plan(parse_plan("1. Leer el índice — abrir Indice.md\n2. Reordenar", ""));
    done(&mut task, 0, "Leí 38 documentos.");
    task.add_guidance(Some("s1"), "Mirá también Anexos.").expect("guide");
    assert_eq!(focus_node(&task, None).expect("task"), FocusNode::Task);
    assert_eq!(focus_node(&task, Some("s1")).expect("step"), FocusNode::Step(0));
    assert_eq!(focus_node(&task, Some("r1")).expect("review"), FocusNode::Review(1));
    for wrong in ["s9", "r7", "x", "r0", "s1;DROP"] {
        assert!(focus_node(&task, Some(wrong)).is_err(), "{wrong}");
    }
    let node = focus_node(&task, Some("s1")).expect("step");
    assert_eq!(focus_label(&task, node), "Paso 1 · Leer el índice");
    let context = chat_context(&task, node, Some((AiTaskPhase::Executor, Some(1))));
    assert!(context.contains("(task: t1)"));
    assert!(context.contains("Ahora trabaja el Ejecutor en el paso 2."));
    assert!(context.contains("La persona tocó el paso 1 «Leer el índice»"));
    assert!(context.contains("Leí 38 documentos.") && context.contains("Mirá también Anexos."));
    assert!(context.contains("guide_ai_task") && context.contains("edit_ai_task_step") && context.contains("pause_ai_task"));
}

#[test]
fn the_pause_and_guidance_tools_read_their_step_by_number() {
    use super::tools::{guidance, pause_request, step_edit, PauseRequest};
    let mut task = task();
    task.set_plan(parse_plan("1. A\n2. B", ""));
    task.status = AiTaskStatus::Running;
    assert_eq!(pause_request(&task, &serde_json::json!({ "task": "t1" })).expect("now"), PauseRequest::Now);
    assert_eq!(
        pause_request(&task, &serde_json::json!({ "task": "t1", "step": 2 })).expect("before"),
        PauseRequest::BeforeStep { step_id: "s2".into(), pause: true }
    );
    assert!(pause_request(&task, &serde_json::json!({ "task": "t1", "step": 5 })).is_err());
    assert!(pause_request(&task, &serde_json::json!({ "task": "t1", "clear": true })).is_err());
    assert_eq!(step_edit(&task, &serde_json::json!({ "task": "t1", "step": "2", "detail": "Otra cosa" })).expect("edit").step_id, "s2");
    assert!(step_edit(&task, &serde_json::json!({ "task": "t1", "detail": "sin paso" })).is_err());
    assert_eq!(guidance(&task, &serde_json::json!({ "task": "t1", "text": "Dale" })).expect("guide").step_id, None);
    task.status = AiTaskStatus::Completed;
    assert!(guidance(&task, &serde_json::json!({ "task": "t1", "text": "Dale" })).is_err(), "an ended task does not work anymore");
    assert!(pause_request(&task, &serde_json::json!({ "task": "t1" })).is_err());
}

#[test]
fn the_detail_names_every_node_the_side_chat_can_talk_about() {
    let mut task = task();
    task.set_plan(parse_plan("1. Leer\n2. Escribir", ""));
    let detail = views::detail(&task, &jiff::tz::TimeZone::UTC, 2_000);
    let nodes = detail.nodes.iter().map(|node| (node.id.as_str(), node.label.as_str())).collect::<Vec<_>>();
    assert_eq!(nodes, [("start", "Pedido"), ("plan", "Plan"), ("s1", "Paso 1 · Leer"), ("s2", "Paso 2 · Escribir"), ("r1", "Review 1"), ("fin", "Resultado")]);
}

#[test]
fn a_step_may_run_a_workflow_without_the_model() {
    use crate::workflows::PortSpec;
    let steps = parse_plan(
        "1. Leer el banco — bajar el CSV\n2. Cargar los gastos — con el workflow [workflow: gastos_del_mes {\"path\": \"Banco/oct.csv\"}]\n3. Avisar — [workflow: avisar] al final",
        "x",
    );
    assert_eq!(steps[1].title, "Cargar los gastos");
    assert_eq!(steps[1].detail, "con el workflow");
    assert_eq!(steps[1].workflow, Some(super::StepWorkflow { name: "gastos_del_mes".into(), inputs: serde_json::json!({ "path": "Banco/oct.csv" }).as_object().cloned().expect("inputs") }));
    assert_eq!(steps[2].workflow.as_ref().map(|workflow| workflow.name.as_str()), Some("avisar"));
    let mut resolved = steps.clone();
    super::resolve_workflows(&mut resolved, &["gastos_del_mes".to_string()]);
    assert!(resolved[1].workflow.is_some() && resolved[2].workflow.is_none(), "an unknown workflow is dropped");

    let mut task = task();
    task.set_plan(resolved);
    let port = |name: &str, required: bool| PortSpec { name: name.into(), kind: crate::agent_scripts::ParameterKind::String, required, description: String::new() };
    // The plan wrote path; moneda comes from an earlier workflow's output.
    task.steps[0].status = StepStatus::Done;
    task.steps[0].workflow_output = serde_json::json!({ "moneda": "ARS" }).as_object().cloned();
    let inputs = super::step_workflow_inputs(&task, 1, &[port("path", true), port("moneda", true)]).expect("known");
    assert_eq!(serde_json::Value::Object(inputs), serde_json::json!({ "path": "Banco/oct.csv", "moneda": "ARS" }));
    assert!(super::step_workflow_inputs(&task, 1, &[port("cuenta", true)]).is_none(), "a missing required input goes to the executor");
    assert!(super::step_workflow_inputs(&task, 0, &[]).is_none(), "a step without a workflow");
    assert!(executor_request(&task, 1).contains("Este paso es correr el workflow gastos_del_mes"));
}

#[test]
fn the_planner_and_the_executor_work_one_source_at_a_time() {
    use super::prompts::{phase_guidance, APPLY_AS_YOU_READ, ONE_SOURCE_AT_A_TIME};
    use super::AiTaskPhase;
    assert!(phase_guidance(AiTaskPhase::Planner).contains(ONE_SOURCE_AT_A_TIME));
    assert!(phase_guidance(AiTaskPhase::Executor).contains(APPLY_AS_YOU_READ));
    assert!(!phase_guidance(AiTaskPhase::Review).contains(ONE_SOURCE_AT_A_TIME));
    assert!(ONE_SOURCE_AT_A_TIME.contains("un paso por fuente que la lea y aplique en ese mismo paso"));
    // Pasted status of the team is a source; what each person does is not
    // a step of the task, and the meetings the goal names get their steps.
    assert!(ONE_SOURCE_AT_A_TIME.contains("nunca un paso tuyo") && ONE_SOURCE_AT_A_TIME.contains("uno por reunión que lea su nota entera"));
    assert!(ONE_SOURCE_AT_A_TIME.contains("list_saved_meetings") && ONE_SOURCE_AT_A_TIME.contains("read_library_documents"));
    assert!(phase_guidance(AiTaskPhase::Review).contains("cada fuente que nombra el objetivo"));
    assert!(phase_guidance(AiTaskPhase::Review).contains("escribí siempre RESULTADO"));
}

#[test]
fn the_end_of_a_task_says_how_it_ended_and_gives_the_report() {
    use super::prompts::finished_message;
    let step = |title: &str| PlannedStep { title: title.into(), detail: String::new(), agent: None, workflow: None };
    let mut finished = task();
    finished.set_plan(vec![step("Reunión del lunes"), step("Reunión del martes"), step("Reunión del jueves")]);
    done(&mut finished, 0, "Creé 3 tarjetas en Sprint actual.");
    done(&mut finished, 1, "Creé 2 tarjetas.");
    done(&mut finished, 2, "Informe: 7 tareas nuevas, 2 bloqueadas.");
    finished.status = AiTaskStatus::Completed;
    // The review's result, which is the report when one was asked for.
    finished.result = Some("Informe de las reuniones:\n- 7 tareas nuevas".into());
    let message = finished_message(&finished);
    assert!(message.starts_with("**Terminé la tarea «Ordenar la wiki»** · 3 de 3 pasos hechos."), "{message}");
    assert!(message.ends_with("Informe de las reuniones:\n- 7 tareas nuevas"));
    // Without a result, the last step's report.
    finished.result = None;
    assert!(finished_message(&finished).ends_with("Informe: 7 tareas nuevas, 2 bloqueadas."));

    // A task that failed says why, what it did and what was left.
    let mut failed = task();
    failed.set_plan(vec![step("Reunión del lunes"), step("Reunión del martes"), step("Reunión del jueves")]);
    done(&mut failed, 0, "Creé 3 tarjetas.");
    failed.steps[1].status = StepStatus::Failed;
    failed.steps[1].report = Some("NO TERMINADO: el tablero no existe.".into());
    failed.status = AiTaskStatus::Failed;
    failed.error = Some("Un paso no se pudo terminar.".into());
    let message = finished_message(&failed);
    assert!(message.starts_with("**La tarea «Ordenar la wiki» falló** · 1 de 3 pasos hechos."), "{message}");
    assert!(message.contains("**Motivo:** Un paso no se pudo terminar."));
    assert!(message.contains("- ✓ Reunión del lunes\n- ✗ Reunión del martes: NO TERMINADO: el tablero no existe."));
    assert!(message.contains("Faltaron 1 paso."));
    assert!(message.ends_with("La podés reanudar desde Notia → Tareas IA o pidiéndomelo."));
}

#[test]
fn a_phase_reads_the_whole_report_of_a_step_of_its_own_task() {
    use super::prompts::STEP_REPORTS;
    use super::tools::{detail_view, resolve_task_in, wanted_step};
    for phase in [AiTaskPhase::Planner, AiTaskPhase::Executor, AiTaskPhase::Review] {
        assert!(phase_guidance(phase).contains(STEP_REPORTS));
    }
    let mut own = task();
    own.set_plan(vec![PlannedStep { title: "Leer la reunión".into(), detail: String::new(), agent: None, workflow: None }]);
    done(&mut own, 0, &"dato ".repeat(1_000));
    let tasks = vec![own];
    // Without task, a phase reads its own task; outside one, it is asked for.
    let arguments = serde_json::json!({ "step": 1 });
    let read = resolve_task_in(&tasks, &arguments, Some("t1")).expect("own task");
    let view = detail_view(read, wanted_step(&arguments));
    assert_eq!(view["steps"][0]["report"].as_str().map(|report| report.chars().count()), Some(5_000));
    assert!(resolve_task(&tasks, &arguments).is_err());
}

/// A step that failed (a note that already existed, a tool that was
/// missing) ended the task for the person (2026-12-04): now the task plans
/// again what is missing, keeping the steps done, with why it failed.
#[test]
fn a_failed_step_makes_the_task_plan_again_what_is_missing() {
    let mut task = task();
    task.set_plan(parse_plan("1. Listar las reuniones\n2. Nombrar a los hablantes de la primera\n3. Nombrar a los hablantes de la segunda", ""));
    done(&mut task, 0, "Tres reuniones de hoy.");
    task.steps[1].report = Some("Creé la nota Identificacion.md.".into());
    assert!(task.recover(1, "Ejecutor: El documento ya existe: Identificacion.md"));
    assert_eq!(task.recoveries, 1);
    assert_eq!(task.next_work(), NextWork::Plan);
    assert_eq!(task.steps.len(), 1, "only the step done stays");
    let request = super::prompts::planner_request(&task, &[], &[]);
    assert!(request.contains("Tres reuniones de hoy."));
    assert!(request.contains("El paso 2 «Nombrar a los hablantes de la primera» falló: Ejecutor: El documento ya existe"));
    assert!(request.contains("Creé la nota Identificacion.md."));
    assert!(request.contains("intento 1 de 2"));
    assert!(!request.contains("El objetivo se corrigió"));
    let zone = jiff::tz::TimeZone::UTC;
    assert_eq!(super::views::card(&task, &zone, 2_000).phase_label, "Un paso falló: planifica de nuevo lo que falta (1 de 2)");
    task.set_plan(parse_plan("1. Nombrar con identify_meeting_speakers la reunión de las 12:11", ""));
    assert_eq!(task.recovery, None);
    assert_eq!(task.steps.len(), 2);
    assert_eq!(task.steps[1].round, 1);
    assert_eq!(task.next_work(), NextWork::Execute(1));
    // After `MAX_RECOVERIES` the step fails for the person.
    assert!(task.recover(1, "falló otra vez"));
    task.set_plan(parse_plan("1. Otra forma", ""));
    assert!(!task.recover(1, "y otra"));
    assert_eq!(task.recoveries, MAX_RECOVERIES);
    // A task stored before the count reads as none.
    let stored: AiTask = serde_json::from_value(serde_json::to_value(super::tests::task()).expect("json")).expect("task");
    assert_eq!((stored.recoveries, stored.recovery), (0, None));
}

/// A task that fails its first step plans again from the start, also
/// told why.
#[test]
fn a_task_without_steps_done_plans_again_knowing_what_failed() {
    let mut task = task();
    task.set_plan(parse_plan("1. Listar las reuniones\n2. Nombrar", ""));
    assert!(task.recover(0, "La herramienta solicitada no está disponible para esta operación."));
    assert!(task.steps.is_empty());
    assert_eq!(task.next_work(), NextWork::Plan);
    let request = super::prompts::planner_request(&task, &[], &[]);
    assert!(request.contains("El paso 1 «Listar las reuniones» falló"));
    assert!(!request.contains("Lo que ya se hizo"));
    // The person's correction of the goal drops the note.
    task.replan(Some("Otro objetivo"), false);
    assert_eq!(task.recovery, None);
}

/// «Me darías la lista de las acciones IA»: the step listed them and the
/// review approved without a result, with a question in its comments, which
/// reached Telegram instead of the list (2026-12-04).
#[test]
fn an_approval_without_a_result_leaves_the_last_report() {
    let mut task = task();
    task.set_plan(parse_plan("1. Listar las acciones IA", ""));
    done(&mut task, 0, "| # | Acción | Estado |\n| 1 | Revisión de cada hora | Pausada |");
    let effect = task.apply_review(parse_review("VEREDICTO: aprobada\nCOMENTARIOS: Si querés que siga así, podés confirmar."), 2_000);
    assert_eq!(effect, ReviewEffect::Approved);
    assert!(task.result.as_deref().is_some_and(|result| result.contains("Revisión de cada hora")));
    assert_eq!(task.reviews[0].feedback, "Si querés que siga así, podés confirmar.");
    // With several steps, what each one did, under its title.
    let mut many = super::tests::task();
    many.set_plan(parse_plan("1. Volcar el status de Leandro\n2. Volcar el status de Doris", ""));
    done(&mut many, 0, "Comenté la tarjeta de monitoreo.");
    done(&mut many, 1, "Comenté la tarjeta de APIM.");
    many.apply_review(parse_review("VEREDICTO: aprobada\nCOMENTARIOS: Todo bien."), 1);
    assert_eq!(
        many.result.as_deref(),
        Some("**1. Volcar el status de Leandro**\nComenté la tarjeta de monitoreo.\n\n**2. Volcar el status de Doris**\nComenté la tarjeta de APIM.")
    );
    // A result the review wrote is still the one that goes.
    let mut written = super::tests::task();
    written.set_plan(parse_plan("1. A", ""));
    done(&mut written, 0, "Informe de A.");
    written.apply_review(parse_review("VEREDICTO: aprobada\nRESULTADO: A está hecho."), 1);
    assert_eq!(written.result.as_deref(), Some("A está hecho."));
}
