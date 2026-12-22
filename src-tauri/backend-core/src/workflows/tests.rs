use serde_json::{json, Map, Value};

use super::ai_node;
use super::image_node;
use super::run::{Next, NodeStatus, RunMachine, RunStatus, RunTrigger};
use super::templates;
use super::tools;
use super::validate::{validate, Availability, Catalog, Validation};
use super::*;
use crate::agent_scripts::{parse_script, AgentScript};

fn scripts() -> Vec<AgentScript> {
    vec![
        parse_script(
            "leer_csv.py",
            "\"\"\"\n---\ndescription: Lee gastos\nreadonly: true\nparameters:\n  - path (string, requerido): CSV\noutputs:\n  - gastos (array): lista\n  - total (number): suma\n---\n\"\"\"\n",
        )
        .expect("leer"),
        parse_script(
            "categorizar.py",
            "\"\"\"\n---\ndescription: Categoriza\nparameters:\n  - gastos (array, requerido): lista\n  - moneda (string): ARS\noutputs:\n  - cantidad (integer): cargados\n---\n\"\"\"\n",
        )
        .expect("categorizar"),
        parse_script("viejo.py", "print(1)\n").expect("viejo"),
    ]
}

fn catalog(scripts: &[AgentScript]) -> Catalog<'_> {
    Catalog { scripts, agents: &[], images: Availability::Available }
}

fn base() -> Workflow {
    from_value(&json!({
        "version": 1,
        "name": "gastos_del_mes",
        "description": "Lee y categoriza.",
        "inputs": [{ "name": "path", "type": "string", "required": true }],
        "outputs": [{ "name": "cargados", "type": "integer" }],
        "nodes": [
            { "id": "leer", "script": "leer_csv", "position": { "x": 100, "y": 0 } },
            { "id": "categorizar", "script": "categorizar", "position": { "x": 400, "y": 0 }, "values": { "moneda": "ARS" } }
        ],
        "edges": [
            { "from": { "node": "$input", "port": "path" }, "to": { "node": "leer", "port": "path" } },
            { "from": { "node": "leer", "port": "gastos" }, "to": { "node": "categorizar", "port": "gastos" } },
            { "from": { "node": "categorizar", "port": "cantidad" }, "to": { "node": "$output", "port": "cargados" } }
        ]
    }))
    .expect("workflow")
}

fn ai_node(id: &str, x: f64, branches: &[&str]) -> Node {
    serde_json::from_value(json!({
        "id": id,
        "kind": "ai",
        "position": { "x": x, "y": 0 },
        "ai": {
            "prompt": "Revisá {{gastos}} y decidí.",
            "inputs": [{ "name": "gastos", "type": "array", "required": true }],
            "outputs": [{ "name": "nota", "type": "string" }],
            "branches": branches,
        }
    }))
    .expect("ai node")
}

fn edge(from: &str, from_port: &str, to: &str, to_port: &str) -> Edge {
    Edge { from: PortRef { node: from.into(), port: from_port.into() }, to: PortRef { node: to.into(), port: to_port.into() } }
}

fn messages(validation: &Validation) -> Vec<String> {
    validation.errors.iter().map(|issue| format!("{}.{}: {}", issue.node.clone().unwrap_or_default(), issue.port.clone().unwrap_or_default(), issue.message)).collect()
}

fn outputs(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object")
}

#[test]
fn a_valid_workflow_runs_its_nodes_in_order_and_passes_the_data() {
    let scripts = scripts();
    let workflow = base();
    let validation = validate(&workflow, &catalog(&scripts));
    assert!(validation.valid, "{:?}", messages(&validation));
    assert_eq!(validation.order, ["leer", "categorizar"]);
    assert!(!validation.read_only, "categorizar does not say it only reads");
    let mut machine = RunMachine::start("r1", workflow, &validation, &json!({ "path": "banco.csv" }), RunTrigger::Manual, 0).expect("start");
    let Next::Node(step) = machine.next(1) else { panic!("first node") };
    assert_eq!((step.id.as_str(), step.arguments.get("path")), ("leer", Some(&json!("banco.csv"))));
    machine.succeed("leer", outputs(json!({ "gastos": [1, 2], "total": 3, "result": { "gastos": [1, 2], "total": 3 } })), 2).expect("leer");
    let Next::Node(step) = machine.next(3) else { panic!("second node") };
    assert_eq!(step.arguments, outputs(json!({ "gastos": [1, 2], "moneda": "ARS" })));
    machine.succeed("categorizar", outputs(json!({ "cantidad": 2 })), 4).expect("categorizar");
    assert_eq!(machine.next(5), Next::Finished);
    machine.finish(6);
    assert_eq!(machine.view().status, RunStatus::Completed);
    assert_eq!(machine.output(), Some(&outputs(json!({ "cargados": 2 }))));
    // A run needs its required inputs, of their type.
    let validation = validate(&base(), &catalog(&scripts));
    assert!(RunMachine::start("r2", base(), &validation, &json!({}), RunTrigger::Manual, 0).expect_err("missing").message.contains("path"));
    assert!(RunMachine::start("r3", base(), &validation, &json!({ "path": 3 }), RunTrigger::Manual, 0).is_ok(), "a number becomes text");
}

#[test]
fn a_node_that_fails_ends_the_run() {
    let scripts = scripts();
    let validation = validate(&base(), &catalog(&scripts));
    let mut machine = RunMachine::start("r", base(), &validation, &json!({ "path": "a.csv" }), RunTrigger::Chat, 0).expect("start");
    let Next::Node(_) = machine.next(1) else { panic!("node") };
    machine.fail("leer", "terminó con el código 1", 2);
    assert_eq!(machine.next(3), Next::Finished);
    assert_eq!(machine.view().status, RunStatus::Failed);
    assert_eq!(machine.view().error.as_deref(), Some("leer: terminó con el código 1"));
    assert_eq!(machine.view().node("categorizar").map(|node| node.status), Some(NodeStatus::Pending));
    // A result that does not fit its input fails the next node.
    let mut machine = RunMachine::start("r", base(), &validation, &json!({ "path": "a.csv" }), RunTrigger::Chat, 0).expect("start");
    let _ = machine.next(1);
    machine.succeed("leer", outputs(json!({ "gastos": "no es lista", "total": 1 })), 2).expect("ok");
    assert_eq!(machine.next(3), Next::Finished);
    assert!(machine.view().error.as_deref().unwrap_or_default().contains("esperaba array"), "{:?}", machine.view().error);
    // A value over 1 MiB never goes through a wire.
    let mut machine = RunMachine::start("r", base(), &validation, &json!({ "path": "a.csv" }), RunTrigger::Chat, 0).expect("start");
    let _ = machine.next(1);
    assert!(machine.succeed("leer", outputs(json!({ "gastos": ["x".repeat(MAX_VALUE_BYTES)], "total": 1 })), 2).is_err());
    assert_eq!(machine.view().status, RunStatus::Failed);
}

#[test]
fn the_validation_finds_every_error_with_its_node_and_port() {
    let scripts = scripts();
    let mut workflow = base();
    // A cycle, a type that does not fit, a second wire into one input, a
    // missing script and a required input without a value.
    workflow.edges.push(edge("categorizar", "cantidad", "leer", "path"));
    workflow.edges.push(edge("leer", "total", "categorizar", "gastos"));
    workflow.nodes.push(Node { id: "falta".into(), kind: NodeKind::Script, script: Some("no_existe".into()), position: Position::default(), timeout_seconds: None, ai: None, image: None, values: Map::new() });
    workflow.nodes.push(Node { id: "sin_valor".into(), kind: NodeKind::Script, script: Some("categorizar".into()), position: Position::default(), timeout_seconds: None, ai: None, image: None, values: Map::new() });
    let validation = validate(&workflow, &catalog(&scripts));
    let found = messages(&validation);
    assert!(!validation.valid);
    for expected in [
        "leer.path: Una entrada recibe un solo cable.",
        "categorizar.gastos: Una salida number no entra en una entrada array.",
        "falta.: No hay un script no_existe en .agent/scripts.",
        "sin_valor.gastos: Es requerida",
        "leer.: Este nodo está en un ciclo",
    ] {
        assert!(found.iter().any(|message| message.starts_with(expected)), "{expected} in {found:#?}");
    }
    assert!(validation.order.is_empty());
}

#[test]
fn types_follow_the_compatibility_rules() {
    use super::validate::{compatible, PortKind};
    use crate::agent_scripts::ParameterKind::*;
    let typed = PortKind::Typed;
    assert!(compatible(typed(Integer), typed(Number)));
    assert!(!compatible(typed(Number), typed(Integer)));
    assert!(compatible(typed(Array), typed(String)), "anything goes into a text as JSON");
    assert!(!compatible(typed(Image), typed(String)));
    assert!(compatible(typed(Image), typed(Image)));
    assert!(compatible(PortKind::Any, typed(Image)), "result is checked when it runs");
    assert!(!compatible(PortKind::Control, typed(String)) && !compatible(typed(String), PortKind::Control));
    assert!(validate(&base(), &catalog(&scripts())).compatibility["integer"].contains(&"number"));
}

#[test]
fn a_wire_beats_a_fixed_value_and_repeated_wires_go() {
    let mut workflow = base();
    workflow.nodes[1].values.insert("gastos".into(), json!([9]));
    workflow.edges.push(workflow.edges[1].clone());
    normalize(&mut workflow);
    assert!(!workflow.nodes[1].values.contains_key("gastos"));
    assert_eq!(workflow.nodes[1].values.get("moneda"), Some(&json!("ARS")));
    assert_eq!(workflow.edges.len(), 3);
    // The file round-trips.
    assert_eq!(parse(&to_file(&workflow)).expect("parsed"), workflow);
}

#[test]
fn an_old_script_without_outputs_chains_by_its_result() {
    let scripts = scripts();
    let mut workflow = base();
    workflow.nodes.push(Node { id: "viejo".into(), kind: NodeKind::Script, script: Some("viejo".into()), position: Position { x: 700.0, y: 0.0 }, timeout_seconds: None, ai: None, image: None, values: Map::new() });
    workflow.edges.push(edge("categorizar", "result", "viejo", "$run"));
    let validation = validate(&workflow, &catalog(&scripts));
    assert!(messages(&validation).iter().any(|message| message.contains("A $run solo llega una rama")), "{:?}", messages(&validation));
    workflow.edges.pop();
    workflow.outputs.push(PortSpec { name: "todo".into(), kind: crate::agent_scripts::ParameterKind::Object, required: false, description: String::new() });
    workflow.edges.push(edge("viejo", "result", "$output", "todo"));
    let validation = validate(&workflow, &catalog(&scripts));
    assert!(validation.valid, "{:?}", messages(&validation));
    assert_eq!(validation.ports["viejo"].outputs.iter().map(|port| port.name.as_str()).collect::<Vec<_>>(), ["result"]);
}

fn branching() -> Workflow {
    let mut workflow = base();
    workflow.nodes.push(ai_node("revisar", 700.0, &["normal", "revisar"]));
    for (id, x) in [("avisar", 1000.0), ("archivar", 1000.0), ("despues", 1300.0)] {
        workflow.nodes.push(Node { id: id.into(), kind: NodeKind::Script, script: Some("viejo".into()), position: Position { x, y: if id == "avisar" { 0.0 } else { 200.0 } }, timeout_seconds: None, ai: None, image: None, values: Map::new() });
    }
    workflow.edges.push(edge("leer", "gastos", "revisar", "gastos"));
    workflow.edges.push(edge("revisar", "$branch:revisar", "avisar", "$run"));
    workflow.edges.push(edge("revisar", "$branch:normal", "archivar", "$run"));
    // `despues` needs what `avisar` gives: skipped in a chain.
    workflow.nodes.last_mut().expect("despues").kind = NodeKind::Ai;
    workflow.nodes.last_mut().expect("despues").script = None;
    workflow.nodes.last_mut().expect("despues").ai = ai_node("despues", 1300.0, &[]).ai;
    workflow.edges.push(edge("avisar", "result", "despues", "gastos"));
    workflow
}

#[test]
fn an_ai_node_chooses_a_branch_and_the_other_nodes_are_skipped() {
    let scripts = scripts();
    let workflow = branching();
    let validation = validate(&workflow, &catalog(&scripts));
    assert!(validation.valid, "{:?}", messages(&validation));
    assert_eq!(validation.order, ["leer", "categorizar", "revisar", "avisar", "archivar", "despues"]);
    let mut machine = RunMachine::start("r", workflow, &validation, &json!({ "path": "a.csv" }), RunTrigger::Task, 0).expect("start");
    let _ = machine.next(1);
    machine.succeed("leer", outputs(json!({ "gastos": [1], "total": 1 })), 2).expect("leer");
    let _ = machine.next(3);
    machine.succeed("categorizar", outputs(json!({ "cantidad": 1 })), 4).expect("cat");
    let Next::Node(step) = machine.next(5) else { panic!("ai") };
    assert_eq!(step.id, "revisar");
    assert!(machine.choose_branch("revisar", "inventada").is_err(), "a branch the model invents fails");
    machine.choose_branch("revisar", "normal").expect("branch");
    machine.succeed("revisar", outputs(json!({ "nota": "ok" })), 6).expect("ai");
    let Next::Node(step) = machine.next(7) else { panic!("archivar") };
    assert_eq!(step.id, "archivar");
    machine.succeed("archivar", outputs(json!({ "result": 1 })), 8).expect("archivar");
    assert_eq!(machine.next(9), Next::Finished);
    for id in ["avisar", "despues"] {
        assert_eq!(machine.view().node(id).map(|node| node.status), Some(NodeStatus::Skipped), "{id}");
    }
    machine.finish(10);
    assert_eq!(machine.view().status, RunStatus::Completed);
    assert!(machine.state_summary().contains("revisar: hecho (eligió la rama normal)"), "{}", machine.state_summary());
}

#[test]
fn an_ai_node_may_stop_the_workflow() {
    let scripts = scripts();
    let workflow = branching();
    let validation = validate(&workflow, &catalog(&scripts));
    let mut machine = RunMachine::start("r", workflow, &validation, &json!({ "path": "a.csv" }), RunTrigger::Action, 0).expect("start");
    let _ = machine.next(1);
    machine.succeed("leer", outputs(json!({ "gastos": [1], "total": 1 })), 2).expect("leer");
    let _ = machine.next(3);
    machine.succeed("categorizar", outputs(json!({ "cantidad": 1 })), 4).expect("cat");
    let _ = machine.next(5);
    machine.stop("revisar", "El CSV está vacío.", Map::new(), 6);
    assert_eq!(machine.next(7), Next::Finished);
    assert_eq!(machine.view().status, RunStatus::Stopped);
    assert_eq!(machine.view().stop_reason.as_deref(), Some("El CSV está vacío."));
    assert!(machine.view().nodes.iter().filter(|node| node.id != "leer" && node.id != "categorizar" && node.id != "revisar").all(|node| node.status == NodeStatus::Skipped));
}

#[test]
fn an_output_of_a_skipped_node_is_null_and_marked() {
    let scripts = scripts();
    let mut workflow = branching();
    workflow.outputs.push(PortSpec { name: "aviso".into(), kind: crate::agent_scripts::ParameterKind::Object, required: false, description: String::new() });
    workflow.edges.push(edge("avisar", "result", "$output", "aviso"));
    let validation = validate(&workflow, &catalog(&scripts));
    let mut machine = RunMachine::start("r", workflow, &validation, &json!({ "path": "a.csv" }), RunTrigger::Action, 0).expect("start");
    while let Next::Node(step) = machine.next(1) {
        if step.id == "revisar" {
            machine.choose_branch("revisar", "normal").expect("branch");
        }
        let given = match step.id.as_str() {
            "leer" => json!({ "gastos": [1], "total": 1 }),
            "categorizar" => json!({ "cantidad": 1 }),
            _ => json!({ "result": {}, "nota": "x" }),
        };
        machine.succeed(&step.id, outputs(given), 2).expect("node");
    }
    machine.finish(3);
    assert_eq!(machine.view().skipped_outputs, ["aviso"]);
    assert_eq!(machine.output().and_then(|output| output.get("aviso")), Some(&Value::Null));
}

#[test]
fn the_ai_node_checks_its_prompt_ports_and_branches() {
    let scripts = scripts();
    let mut workflow = base();
    let mut node = ai_node("revisar", 700.0, &["solo"]);
    if let Some(ai) = node.ai.as_mut() {
        ai.prompt = "Mirá {{inexistente}}".into();
        ai.agent = Some("contador.md".into());
        ai.outputs.push(PortSpec { name: "result".into(), kind: crate::agent_scripts::ParameterKind::String, required: false, description: String::new() });
    }
    workflow.nodes.push(node);
    workflow.edges.push(edge("leer", "gastos", "revisar", "gastos"));
    let found = messages(&validate(&workflow, &catalog(&scripts)));
    for expected in ["El prompt nombra {{inexistente}}", "No hay un agente contador.md", "result ya es la salida", "necesita al menos dos"] {
        assert!(found.iter().any(|message| message.contains(expected)), "{expected} in {found:#?}");
    }
    // An AI node that writes makes the workflow not read-only; one that reads keeps it.
    let mut reader = base();
    reader.nodes.retain(|node| node.id == "leer");
    reader.edges.retain(|edge| edge.to.node == "leer");
    reader.outputs.clear();
    let mut node = ai_node("revisar", 700.0, &[]);
    node.ai.as_mut().expect("ai").tools = ToolMode::Read;
    reader.nodes.push(node);
    reader.edges.push(edge("leer", "gastos", "revisar", "gastos"));
    assert!(validate(&reader, &catalog(&scripts)).read_only);
    reader.nodes[1].ai.as_mut().expect("ai").tools = ToolMode::Write;
    assert!(!validate(&reader, &catalog(&scripts)).read_only);
}

#[test]
fn placeholders_take_the_inputs_values() {
    let values = outputs(json!({ "gastos": [1, 2], "tema": "faros" }));
    assert_eq!(templates::placeholders("{{tema}} y {{ gastos }} y {{tema}} y {{$x}}"), ["tema", "gastos"]);
    assert_eq!(templates::render("Dibujá {{tema}}: {{gastos}} {{nada}}.", &values), "Dibujá faros: [\n  1,\n  2\n] .");
    assert_eq!(templates::unknown("{{tema}} {{otro}}", ["tema"].into_iter()), ["otro"]);
}

#[test]
fn the_ai_node_request_and_answer() {
    let node = ai_node("revisar", 0.0, &["normal", "revisar"]);
    let config = node.ai.expect("ai");
    let mut config_with_extra = config.clone();
    config_with_extra.inputs.push(PortSpec { name: "foto".into(), kind: crate::agent_scripts::ParameterKind::Image, required: false, description: String::new() });
    let inputs = outputs(json!({ "gastos": [1], "foto": { "image": "a", "mimeType": "image/png" }, "extra": "x" }));
    let request = ai_node::request(&config_with_extra, "gastos_del_mes", "revisar", &inputs, "- leer: hecho");
    assert!(request.contains("Revisá [\n  1\n] y decidí."), "{request}");
    assert!(request.contains("\"foto\": \"[imagen adjunta 1]\""), "{request}");
    assert!(request.contains("\"$branch\": la rama por la que sigue el workflow, una de \"normal\", \"revisar\""), "{request}");
    assert!(request.contains("- \"nota\" (string)"));
    assert_eq!(ai_node::image_inputs(&config_with_extra, &inputs), ["foto"]);

    let answer = ai_node::parse_answer(&config, "```json\n{\"nota\": \"bien\", \"$branch\": \"revisar\"}\n```").expect("answer");
    assert_eq!((answer.branch.as_deref(), answer.outputs.get("nota")), (Some("revisar"), Some(&json!("bien"))));
    assert_eq!(ai_node::node_outputs(&answer)["result"], json!({ "nota": "bien" }));
    assert!(ai_node::parse_answer(&config, "{\"$branch\": \"normal\"}").expect_err("missing").contains("falta la clave nota"));
    assert!(ai_node::parse_answer(&config, "{\"nota\": \"x\"}").expect_err("branch").contains("falta $branch"));
    assert!(ai_node::parse_answer(&config, "{\"nota\": \"x\", \"$branch\": \"otra\"}").is_err());
    assert!(ai_node::parse_answer(&config, "no sé").expect_err("json").contains("no es un objeto JSON"));
    let mut typed = config.clone();
    typed.outputs[0].kind = crate::agent_scripts::ParameterKind::Integer;
    assert!(ai_node::parse_answer(&typed, "{\"nota\": \"x\", \"$branch\": \"normal\"}").expect_err("type").contains("esperaba integer"));
    let stop = ai_node::parse_answer(&config, "Listo: {\"$stop\": \"No hay gastos.\"}").expect("stop");
    assert_eq!(stop.stop.as_deref(), Some("No hay gastos."));
    assert!(ai_node::correction("falta la clave nota").contains("falta la clave nota"));
}

#[test]
fn the_image_node_generates_or_edits() {
    let config = ImageNodeConfig { prompt: "Un faro de {{tema}}".into(), aspect: Some("16:9".into()), ..Default::default() };
    let step = image_node::job(&config, &outputs(json!({ "tema": "noche" })), 7).expect("job");
    assert_eq!((step.job.prompt.as_str(), step.job.size, step.edit), ("Un faro de noche", Some((1344, 768)), false));
    let wired = image_node::job(&config, &outputs(json!({ "prompt": "Un barco", "seed": 42 })), 7).expect("wired");
    assert_eq!((wired.job.prompt.as_str(), wired.job.seed), ("Un barco", 42));
    let edit = image_node::job(&config, &outputs(json!({ "image": image_node::image_value("img1", 10, 10) })), 7).expect("edit");
    assert!(edit.edit && edit.job.reference.as_deref() == Some(image_node::INPUT_IMAGE_REFERENCE));
    assert!(image_node::job(&ImageNodeConfig::default(), &Map::new(), 1).is_err());
    assert!(image_node::check_size(&ImageNodeConfig { aspect: Some("5:1".into()), ..Default::default() }).is_err());
    assert!(image_node::is_valid_folder("Imagenes/Workflows") && !image_node::is_valid_folder("../afuera") && !image_node::is_valid_folder("/abs") && !image_node::is_valid_folder("C:/x"));
    assert_eq!(image_node::image_id(&image_node::image_value("img-1", 1, 1)), Some("img-1"));
    assert_eq!(image_node::image_id(&json!({ "image": "../x" })), None);
}

#[test]
fn an_image_node_is_checked_and_warns_where_images_are_missing() {
    let scripts = scripts();
    let mut workflow = base();
    workflow.nodes.push(serde_json::from_value(json!({ "id": "portada", "kind": "image", "position": { "x": 900, "y": 0 }, "image": { "prompt": "", "saveTo": "../x" } })).expect("image"));
    let validation = validate(&workflow, &Catalog { scripts: &scripts, agents: &[], images: Availability::Unavailable("En esta PC faltan los modelos de imágenes.") });
    let found = messages(&validation);
    assert!(found.iter().any(|message| message.starts_with("portada.prompt: Falta el prompt")), "{found:#?}");
    assert!(found.iter().any(|message| message.contains("carpeta de la biblioteca")), "{found:#?}");
    assert_eq!(validation.warnings.len(), 1, "the engine's availability is a warning, not an error");
    assert!(!validation.read_only);
    // A wire into prompt is enough.
    workflow.nodes.last_mut().expect("portada").image = Some(ImageNodeConfig::default());
    workflow.edges.push(edge("$input", "path", "portada", "prompt"));
    assert!(validate(&workflow, &catalog(&scripts)).valid);
    assert!(workflow.uses_images() && workflow.run_timeout() == IMAGE_RUN_TIMEOUT);
}

#[test]
fn a_workflow_may_not_run_itself_from_its_ai_node() {
    assert!(check_nesting(&[], "a").is_ok());
    assert!(check_nesting(&["a".into(), "b".into()], "a").expect_err("self").message.contains("a sí mismo"));
    let deep = (0..MAX_NESTING).map(|index| format!("w{index}")).collect::<Vec<_>>();
    assert!(check_nesting(&deep, "otro").is_err());
}

#[test]
fn the_tools_show_the_changes_and_the_diagram() {
    let old = base();
    let mut new = branching();
    new.nodes[0].position.x = 999.0;
    let changes = tools::changes(Some(&old), &new);
    assert!(changes.contains(&"+ nodo revisar (IA)".to_string()), "{changes:?}");
    assert!(changes.contains(&"+ cable revisar.$branch:revisar → avisar.$run".to_string()), "{changes:?}");
    assert!(!changes.iter().any(|line| line.contains("nodo leer")), "a node that only moved is not a change");
    let detail = tools::save_detail(Some(&old), &new);
    assert!(detail.starts_with(".agent/workflows/gastos_del_mes.json") && detail.contains("```mermaid\nflowchart LR"), "{detail}");
    assert!(tools::diagram(&new).contains("n_revisar -->|rama revisar| n_avisar"));
    assert_eq!(tools::save_summary(&new, false), "Crear el workflow gastos_del_mes");
    let scripts = scripts();
    let summary = super::views::summary(&old, &validate(&old, &catalog(&scripts)));
    let description = tools::run_tool_description("Corre un workflow.", &[summary]);
    assert!(description.contains("- gastos_del_mes(path*: string) -> cargados: integer: Lee y categoriza."), "{description}");
    let request = tools::RunRequest::from_arguments(&json!({ "name": "gastos_del_mes", "inputs": { "path": "a" } })).expect("run");
    assert_eq!(request.inputs, json!({ "path": "a" }));
    assert!(tools::save_definition(&json!({ "definition": "{\"name\": \"Mal Nombre\"}" })).is_err());
    assert!(tools::save_definition(&json!({ "definition": to_file(&old) })).is_ok(), "the definition may come as a JSON string");
}

#[test]
fn the_palette_lists_the_scripts_with_their_ports() {
    let scripts = scripts();
    let palette = super::views::palette(&Catalog { scripts: &scripts, agents: &["contador.md".into()], images: Availability::Unavailable("Las imágenes se generan en la PC con Windows o Linux.") }, None);
    let leer = palette.scripts.iter().find(|script| script.name == "leer_csv").expect("leer");
    assert_eq!(leer.inputs.iter().map(|port| port.name.as_str()).collect::<Vec<_>>(), ["path"]);
    assert_eq!(leer.outputs.iter().map(|port| port.name.as_str()).collect::<Vec<_>>(), ["gastos", "total", "result"]);
    assert!(!palette.image.available && palette.can_run && palette.agents == ["contador.md"]);
    assert!(palette.aspects.contains(&"16:9"));
}

#[test]
fn the_editor_sends_operations_and_rust_applies_them() {
    use super::edit::{apply, typed_value, EditOperation};
    use super::validate::PortKind;
    let scripts = scripts();
    let catalog = catalog(&scripts);
    let operation = |json: Value| serde_json::from_value::<EditOperation>(json).expect("operation");
    let workflow = Workflow::empty("nuevo");
    let workflow = apply(workflow, operation(json!({ "type": "addNode", "kind": "script", "script": "leer_csv", "position": { "x": 10, "y": 20 } })), &catalog).expect("add");
    let workflow = apply(workflow, operation(json!({ "type": "addNode", "kind": "script", "script": "leer_csv", "position": { "x": 30, "y": 20 } })), &catalog).expect("add again");
    assert_eq!(workflow.nodes.iter().map(|node| node.id.as_str()).collect::<Vec<_>>(), ["leer_csv", "leer_csv_2"]);
    assert!(apply(workflow.clone(), operation(json!({ "type": "addNode", "kind": "script", "script": "no_existe", "position": { "x": 0, "y": 0 } })), &catalog).is_err());
    let workflow = apply(workflow, operation(json!({ "type": "addNode", "kind": "ai", "position": { "x": 300, "y": 0 } })), &catalog).expect("ai");
    assert_eq!(workflow.node("ia").and_then(|node| node.ai.as_ref()).map(|ai| ai.inputs[0].name.as_str()), Some("entrada"));
    // A wire that does not fit, or that closes a cycle, is refused.
    assert!(apply(workflow.clone(), operation(json!({ "type": "connect", "from": { "node": "leer_csv", "port": "total" }, "to": { "node": "ia", "port": "entrada" } })), &catalog).is_ok(), "a number goes into a text");
    let mut workflow = apply(workflow, operation(json!({ "type": "connect", "from": { "node": "leer_csv", "port": "gastos" }, "to": { "node": "ia", "port": "entrada" } })), &catalog).expect("wire");
    workflow = apply(workflow, operation(json!({ "type": "connect", "from": { "node": "leer_csv_2", "port": "gastos" }, "to": { "node": "ia", "port": "entrada" } })), &catalog).expect("rewire");
    assert_eq!(workflow.edges.len(), 1, "a second wire into one input replaces the first");
    assert_eq!(workflow.edges[0].from.node, "leer_csv_2");
    assert!(apply(workflow.clone(), operation(json!({ "type": "connect", "from": { "node": "ia", "port": "result" }, "to": { "node": "leer_csv_2", "port": "path" } })), &catalog).expect_err("cycle").message.contains("ciclo"));
    // A typed value takes its port's type; empty clears it.
    workflow = apply(workflow, operation(json!({ "type": "setValue", "node": "leer_csv", "port": "path", "text": "banco.csv" })), &catalog).expect("value");
    assert_eq!(workflow.node("leer_csv").and_then(|node| node.values.get("path")), Some(&json!("banco.csv")));
    workflow = apply(workflow, operation(json!({ "type": "setValue", "node": "leer_csv", "port": "path", "text": "" })), &catalog).expect("clear");
    assert!(workflow.node("leer_csv").is_some_and(|node| node.values.is_empty()));
    assert_eq!(typed_value("3,5", PortKind::Typed(crate::agent_scripts::ParameterKind::Number)).expect("number"), Some(json!(3.5)));
    assert!(typed_value("tres", PortKind::Typed(crate::agent_scripts::ParameterKind::Integer)).is_err());
    assert_eq!(typed_value("[1]", PortKind::Typed(crate::agent_scripts::ParameterKind::Array)).expect("list"), Some(json!([1])));
    // Renaming an AI node's input drops its wire; removing a node drops its wires.
    let mut ai = workflow.node("ia").and_then(|node| node.ai.clone()).expect("ai");
    ai.inputs[0].name = "gastos".into();
    workflow = apply(workflow, EditOperation::SetAi { node: "ia".into(), config: ai }, &catalog).expect("set ai");
    assert!(workflow.edges.is_empty());
    workflow = apply(workflow, operation(json!({ "type": "connect", "from": { "node": "leer_csv", "port": "gastos" }, "to": { "node": "ia", "port": "gastos" } })), &catalog).expect("wire");
    workflow = apply(workflow, operation(json!({ "type": "removeNode", "node": "leer_csv" })), &catalog).expect("remove");
    assert!(workflow.edges.is_empty() && workflow.node("leer_csv").is_none());
    workflow = apply(workflow, operation(json!({ "type": "moveNode", "node": "$output", "position": { "x": 900, "y": 5 } })), &catalog).expect("move");
    assert_eq!(workflow.output_position, Some(Position { x: 900.0, y: 5.0 }));
    workflow = apply(workflow, operation(json!({ "type": "setPorts", "node": "$input", "ports": [{ "name": "mes", "type": "string", "required": true }] })), &catalog).expect("ports");
    assert_eq!(workflow.inputs[0].name, "mes");
}
