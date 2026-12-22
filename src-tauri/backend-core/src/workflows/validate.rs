//! What `validate_workflow` checks: every error at once, each with its node
//! and port so the editor marks them, the warnings (an Image node where the
//! image model is missing), whether the workflow only reads, the order its
//! nodes run in, and the ports of every node, which the editor draws.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use super::{
    plan, templates, NodeKind, PortSpec, ToolMode, Workflow, BRANCH_PREFIX, INPUT_NODE, MAX_BRANCHES, MAX_EDGES, MAX_NODES, MAX_PORTS, MAX_PROMPT_CHARS,
    OUTPUT_NODE, RESULT_PORT, RUN_PORT, VERSION,
};
use crate::agent_scripts::{AgentScript, ParameterKind};

/// What the validation needs from the library and the device.
#[derive(Debug, Clone, Copy)]
pub struct Catalog<'a> {
    pub scripts: &'a [AgentScript],
    /// The prompt files of `.agent/promps`.
    pub agents: &'a [String],
    /// Whether this device generates images, and why not.
    pub images: Availability<'a>,
}

#[derive(Debug, Clone, Copy)]
pub enum Availability<'a> {
    Available,
    Unavailable(&'a str),
}

/// The type of a port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortKind {
    Typed(ParameterKind),
    /// `result`: the whole result, checked when it runs.
    Any,
    /// `$run` and `$branch:x`.
    Control,
}

impl PortKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Typed(kind) => kind.id(),
            Self::Any => "any",
            Self::Control => "control",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Port {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub required: bool,
    pub description: String,
    #[serde(skip)]
    pub port_kind: PortKind,
}

impl Port {
    fn typed(spec: &PortSpec) -> Self {
        Self { name: spec.name.clone(), kind: spec.kind.id(), required: spec.required, description: spec.description.clone(), port_kind: PortKind::Typed(spec.kind) }
    }

    fn new(name: &str, kind: PortKind, required: bool, description: &str) -> Self {
        Self { name: name.to_string(), kind: kind.id(), required, description: description.to_string(), port_kind: kind }
    }
}

/// The inputs a node gets (left) and the outputs it gives (right).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct NodePorts {
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
}

impl NodePorts {
    pub fn input(&self, name: &str) -> Option<&Port> {
        self.inputs.iter().find(|port| port.name == name)
    }

    pub fn output(&self, name: &str) -> Option<&Port> {
        self.outputs.iter().find(|port| port.name == name)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Validation {
    pub valid: bool,
    pub errors: Vec<Issue>,
    pub warnings: Vec<Issue>,
    /// Every script only reads, no AI node writes and there is no Image
    /// node: the planner and the review of an AI task may run it.
    pub read_only: bool,
    pub order: Vec<String>,
    pub ports: BTreeMap<String, NodePorts>,
    /// Which input types each output type may be wired to.
    pub compatibility: BTreeMap<&'static str, Vec<&'static str>>,
}

impl Validation {
    pub fn first_error(&self) -> Option<String> {
        self.errors.first().map(describe)
    }

    /// Every error in one text, for the agent.
    pub fn errors_text(&self) -> String {
        self.errors.iter().map(|issue| format!("- {}", describe(issue))).collect::<Vec<_>>().join("\n")
    }
}

fn describe(issue: &Issue) -> String {
    match (&issue.node, &issue.port) {
        (Some(node), Some(port)) => format!("{node}.{port}: {}", issue.message),
        (Some(node), None) => format!("{node}: {}", issue.message),
        _ => issue.message.clone(),
    }
}

/// Whether an output of `from` may be wired to an input of `to`: the same
/// type, an integer into a number, anything but an image into a text (as
/// JSON), and `result` into anything (checked when it runs). Control ports
/// only go into control ports.
pub fn compatible(from: PortKind, to: PortKind) -> bool {
    match (from, to) {
        (PortKind::Control, PortKind::Control) => true,
        (PortKind::Control, _) | (_, PortKind::Control) => false,
        (PortKind::Any, _) => true,
        (PortKind::Typed(_), PortKind::Any) => true,
        (PortKind::Typed(from), PortKind::Typed(to)) => {
            from == to || (from == ParameterKind::Integer && to == ParameterKind::Number) || (to == ParameterKind::String && from != ParameterKind::Image)
        }
    }
}

/// The compatibility table the editor reads to dim the inputs an output
/// may not reach.
pub fn compatibility_table() -> BTreeMap<&'static str, Vec<&'static str>> {
    let kinds = ParameterKind::ALL.iter().map(|kind| PortKind::Typed(*kind)).chain([PortKind::Any, PortKind::Control]).collect::<Vec<_>>();
    kinds.iter().map(|from| (from.id(), kinds.iter().filter(|to| compatible(*from, **to)).map(|to| to.id()).collect())).collect()
}

const IMAGE_INPUTS: [(&str, ParameterKind, &str); 3] = [
    ("prompt", ParameterKind::String, "Si llega por cable, reemplaza el prompt del nodo."),
    ("image", ParameterKind::Image, "Si llega, el nodo edita esta imagen en lugar de generar una nueva."),
    ("seed", ParameterKind::Integer, "Semilla; al azar si no llega."),
];
const IMAGE_OUTPUTS: [(&str, ParameterKind); 4] = [("image", ParameterKind::Image), ("width", ParameterKind::Integer), ("height", ParameterKind::Integer), ("seed", ParameterKind::Integer)];

/// The ports of a node: a script's parameters and outputs, an AI node's
/// own, an Image node's fixed ones; every node has `$run`.
pub fn node_ports(workflow: &Workflow, node_id: &str, catalog: &Catalog) -> NodePorts {
    let run = Port::new(RUN_PORT, PortKind::Control, false, "Corre solo si le llega una rama elegida.");
    let result = Port::new(RESULT_PORT, PortKind::Any, false, "El resultado entero.");
    if node_id == INPUT_NODE {
        return NodePorts { inputs: Vec::new(), outputs: workflow.inputs.iter().map(Port::typed).collect() };
    }
    if node_id == OUTPUT_NODE {
        return NodePorts { inputs: workflow.outputs.iter().map(Port::typed).collect(), outputs: Vec::new() };
    }
    let Some(node) = workflow.node(node_id) else { return NodePorts::default() };
    match node.kind {
        NodeKind::Script => {
            let script = node.script.as_deref().and_then(|name| catalog.scripts.iter().find(|script| script.name == name));
            let mut inputs = script.map(|script| script.parameters.iter().map(|parameter| Port {
                name: parameter.name.clone(),
                kind: parameter.kind.id(),
                required: parameter.required,
                description: parameter.description.clone(),
                port_kind: PortKind::Typed(parameter.kind),
            }).collect::<Vec<_>>()).unwrap_or_default();
            inputs.push(run);
            let mut outputs = script.map(|script| script.outputs.iter().map(|output| Port {
                name: output.name.clone(),
                kind: output.kind.id(),
                required: false,
                description: output.description.clone(),
                port_kind: PortKind::Typed(output.kind),
            }).collect::<Vec<_>>()).unwrap_or_default();
            if !outputs.iter().any(|output| output.name == RESULT_PORT) {
                outputs.push(result);
            }
            NodePorts { inputs, outputs }
        }
        NodeKind::Ai => {
            let ai = node.ai.clone().unwrap_or_else(|| super::AiNodeConfig { prompt: String::new(), agent: None, tools: ToolMode::None, inputs: Vec::new(), outputs: Vec::new(), branches: Vec::new() });
            let mut inputs = ai.inputs.iter().map(Port::typed).collect::<Vec<_>>();
            inputs.push(run);
            let mut outputs = ai.outputs.iter().map(Port::typed).collect::<Vec<_>>();
            outputs.push(result);
            outputs.extend(ai.branches.iter().map(|branch| Port::new(&format!("{BRANCH_PREFIX}{branch}"), PortKind::Control, false, &format!("Sigue si el nodo elige «{branch}»."))));
            NodePorts { inputs, outputs }
        }
        NodeKind::Image => {
            let mut inputs = IMAGE_INPUTS.iter().map(|(name, kind, description)| Port::new(name, PortKind::Typed(*kind), false, description)).collect::<Vec<_>>();
            inputs.extend(node.image.iter().flat_map(|image| image.inputs.iter().map(Port::typed)));
            inputs.push(run);
            let outputs = IMAGE_OUTPUTS.iter().map(|(name, kind)| Port::new(name, PortKind::Typed(*kind), false, "")).collect();
            NodePorts { inputs, outputs }
        }
    }
}

struct Issues {
    errors: Vec<Issue>,
    warnings: Vec<Issue>,
}

impl Issues {
    fn error(&mut self, node: Option<&str>, port: Option<&str>, message: impl Into<String>) {
        self.errors.push(Issue { node: node.map(str::to_string), port: port.map(str::to_string), message: message.into() });
    }

    fn warning(&mut self, node: Option<&str>, port: Option<&str>, message: impl Into<String>) {
        self.warnings.push(Issue { node: node.map(str::to_string), port: port.map(str::to_string), message: message.into() });
    }
}

fn check_ports(issues: &mut Issues, node: Option<&str>, ports: &[PortSpec], what: &str) {
    let mut seen = HashSet::new();
    if ports.len() > MAX_PORTS {
        issues.error(node, None, format!("Tiene más de {MAX_PORTS} {what}."));
    }
    for port in ports {
        if !super::is_valid_id(&port.name) {
            issues.error(node, Some(&port.name), format!("El nombre de cada {what} va con letras, números o _, sin $."));
        } else if port.name == RESULT_PORT && what.starts_with("salida") {
            issues.error(node, Some(&port.name), "result ya es la salida con el resultado entero: usá otro nombre.");
        } else if !seen.insert(port.name.as_str()) {
            issues.error(node, Some(&port.name), format!("Hay dos {what} con el mismo nombre."));
        }
    }
}

/// Checks a workflow against the library's scripts and agents.
pub fn validate(workflow: &Workflow, catalog: &Catalog) -> Validation {
    let mut issues = Issues { errors: Vec::new(), warnings: Vec::new() };
    if workflow.version != VERSION {
        issues.error(None, None, format!("La versión {} del archivo no se conoce; Notia lee la {VERSION}.", workflow.version));
    }
    if !super::is_valid_name(&workflow.name) {
        issues.error(None, None, "El nombre va en minúsculas, con letras, números y _, empezando con una letra.");
    }
    if workflow.nodes.len() > MAX_NODES {
        issues.error(None, None, format!("Un workflow tiene hasta {MAX_NODES} nodos."));
    }
    if workflow.edges.len() > MAX_EDGES {
        issues.error(None, None, format!("Un workflow tiene hasta {MAX_EDGES} cables."));
    }
    check_ports(&mut issues, Some(INPUT_NODE), &workflow.inputs, "entradas del workflow");
    check_ports(&mut issues, Some(OUTPUT_NODE), &workflow.outputs, "salidas del workflow");

    let mut ids = HashSet::new();
    let mut ports = BTreeMap::new();
    ports.insert(INPUT_NODE.to_string(), node_ports(workflow, INPUT_NODE, catalog));
    ports.insert(OUTPUT_NODE.to_string(), node_ports(workflow, OUTPUT_NODE, catalog));
    let mut read_only = true;
    for node in &workflow.nodes {
        let id = node.id.as_str();
        if !super::is_valid_id(id) || id != id.to_lowercase() {
            issues.error(Some(id), None, "El id de un nodo va en minúsculas, con letras, números o _, sin $.");
        } else if !ids.insert(id) {
            issues.error(Some(id), None, "Hay dos nodos con el mismo id.");
        }
        ports.insert(node.id.clone(), node_ports(workflow, id, catalog));
        match node.kind {
            NodeKind::Script => match node.script.as_deref() {
                None => {
                    issues.error(Some(id), None, "Falta el script del nodo.");
                    read_only = false;
                }
                Some(name) => match catalog.scripts.iter().find(|script| script.name == name) {
                    Some(script) => read_only &= script.read_only,
                    None => {
                        issues.error(Some(id), None, format!("No hay un script {name} en .agent/scripts."));
                        read_only = false;
                    }
                },
            },
            NodeKind::Ai => match node.ai.as_ref() {
                None => issues.error(Some(id), None, "Falta la configuración del nodo IA."),
                Some(ai) => {
                    read_only &= ai.tools != ToolMode::Write;
                    let prompt_chars = ai.prompt.chars().count();
                    if prompt_chars == 0 {
                        issues.error(Some(id), None, "Falta el prompt del nodo IA: qué tiene que hacer con lo que recibe.");
                    } else if prompt_chars > MAX_PROMPT_CHARS {
                        issues.error(Some(id), None, format!("El prompt tiene más de {MAX_PROMPT_CHARS} caracteres."));
                    }
                    for name in templates::unknown(&ai.prompt, ai.inputs.iter().map(|port| port.name.as_str())) {
                        issues.error(Some(id), None, format!("El prompt nombra {{{{{name}}}}}, pero el nodo no tiene esa entrada."));
                    }
                    if let Some(agent) = ai.agent.as_deref() {
                        if !catalog.agents.iter().any(|known| known == agent) {
                            issues.error(Some(id), None, format!("No hay un agente {agent} en .agent/promps."));
                        }
                    }
                    check_ports(&mut issues, Some(id), &ai.inputs, "entradas");
                    check_ports(&mut issues, Some(id), &ai.outputs, "salidas");
                    let mut seen = HashSet::new();
                    for branch in &ai.branches {
                        if !super::is_valid_id(branch) {
                            issues.error(Some(id), None, format!("La rama «{branch}» va con letras, números o _, sin $."));
                        } else if !seen.insert(branch.as_str()) {
                            issues.error(Some(id), None, format!("La rama {branch} está repetida."));
                        }
                    }
                    if ai.branches.len() == 1 {
                        issues.error(Some(id), None, "Un nodo IA con ramas necesita al menos dos.");
                    }
                    if ai.branches.len() > MAX_BRANCHES {
                        issues.error(Some(id), None, format!("Un nodo IA tiene hasta {MAX_BRANCHES} ramas."));
                    }
                }
            },
            NodeKind::Image => {
                read_only = false;
                let image = node.image.clone().unwrap_or_default();
                let wired_prompt = workflow.edges.iter().any(|edge| edge.to.node == id && edge.to.port == "prompt");
                if image.prompt.is_empty() && !wired_prompt {
                    issues.error(Some(id), Some("prompt"), "Falta el prompt: escribilo en el nodo o conectá un cable a prompt.");
                }
                let own = image.inputs.iter().map(|port| port.name.as_str()).chain(IMAGE_INPUTS.iter().map(|(name, _, _)| *name));
                for name in templates::unknown(&image.prompt, own) {
                    issues.error(Some(id), None, format!("El prompt nombra {{{{{name}}}}}, pero el nodo no tiene esa entrada."));
                }
                check_ports(&mut issues, Some(id), &image.inputs, "entradas");
                for port in &image.inputs {
                    if IMAGE_INPUTS.iter().any(|(name, _, _)| *name == port.name) {
                        issues.error(Some(id), Some(&port.name), "Ese nombre ya es una entrada fija del nodo Imagen.");
                    }
                }
                if let Err(message) = super::image_node::check_size(&image) {
                    issues.error(Some(id), None, message);
                }
                if let Some(folder) = image.save_to.as_deref() {
                    if !super::image_node::is_valid_folder(folder) {
                        issues.error(Some(id), None, "La carpeta donde guardar la imagen tiene que ser una carpeta de la biblioteca, sin .. ni rutas absolutas.");
                    }
                }
                if let Availability::Unavailable(reason) = catalog.images {
                    issues.warning(Some(id), None, reason);
                }
            }
        }
    }

    // The wires.
    let mut wired = HashMap::<(&str, &str), usize>::new();
    for edge in &workflow.edges {
        let (from, to) = (&edge.from, &edge.to);
        let source = if from.node == INPUT_NODE || ids.contains(from.node.as_str()) { ports.get(&from.node) } else { None };
        let target = if to.node == OUTPUT_NODE || ids.contains(to.node.as_str()) { ports.get(&to.node) } else { None };
        let Some(source) = source else {
            issues.error(Some(&to.node), Some(&to.port), format!("Un cable sale de {}, que no existe.", from.node));
            continue;
        };
        let Some(target) = target else {
            issues.error(Some(&from.node), Some(&from.port), format!("Un cable va a {}, que no existe.", to.node));
            continue;
        };
        if from.node == to.node {
            issues.error(Some(&to.node), Some(&to.port), "Un nodo no puede conectarse consigo mismo.");
            continue;
        }
        let Some(output) = source.output(&from.port) else {
            issues.error(Some(&from.node), Some(&from.port), "Esa salida no existe.");
            continue;
        };
        let Some(input) = target.input(&to.port) else {
            issues.error(Some(&to.node), Some(&to.port), "Esa entrada no existe.");
            continue;
        };
        if !compatible(output.port_kind, input.port_kind) {
            let message = match (output.port_kind, input.port_kind) {
                (PortKind::Control, _) => "Una rama solo se conecta a $run.".to_string(),
                (_, PortKind::Control) => "A $run solo llega una rama de un nodo IA.".to_string(),
                (from_kind, to_kind) => format!("Una salida {} no entra en una entrada {}.", from_kind.id(), to_kind.id()),
            };
            issues.error(Some(&to.node), Some(&to.port), message);
        }
        let count = wired.entry((to.node.as_str(), to.port.as_str())).or_default();
        *count += 1;
        if *count == 2 && to.port != RUN_PORT {
            issues.error(Some(&to.node), Some(&to.port), "Una entrada recibe un solo cable.");
        }
    }

    // Required inputs and fixed values.
    for node in &workflow.nodes {
        let Some(node_ports) = ports.get(&node.id) else { continue };
        for input in &node_ports.inputs {
            let has_wire = wired.contains_key(&(node.id.as_str(), input.name.as_str()));
            if input.required && !has_wire && !node.values.contains_key(&input.name) {
                issues.error(Some(&node.id), Some(&input.name), "Es requerida: conectale un cable o escribí un valor.");
            }
        }
        for (name, value) in &node.values {
            match node_ports.input(name) {
                Some(input) => {
                    if let PortKind::Typed(kind) = input.port_kind {
                        if kind == ParameterKind::Image {
                            issues.error(Some(&node.id), Some(name), "Una imagen solo llega por cable.");
                        } else if !kind.accepts(value) {
                            issues.error(Some(&node.id), Some(name), format!("El valor fijo tiene que ser {}.", kind.id()));
                        }
                    }
                }
                None if node.kind != NodeKind::Script || node.script.as_deref().is_some_and(|name| catalog.scripts.iter().any(|script| script.name == name)) => {
                    issues.warning(Some(&node.id), Some(name), "Hay un valor para una entrada que no existe: no se usa.");
                }
                None => {}
            }
        }
    }
    for output in &workflow.outputs {
        if !wired.contains_key(&(OUTPUT_NODE, output.name.as_str())) {
            issues.error(Some(OUTPUT_NODE), Some(&output.name), "Cada salida del workflow necesita un cable.");
        }
    }

    let order = match plan::execution_order(workflow) {
        Ok(order) => order,
        Err(nodes) => {
            for node in &nodes {
                issues.error(Some(node), None, "Este nodo está en un ciclo: el workflow no puede volver hacia atrás.");
            }
            Vec::new()
        }
    };
    Validation {
        valid: issues.errors.is_empty(),
        errors: issues.errors,
        warnings: issues.warnings,
        read_only,
        order,
        ports,
        compatibility: compatibility_table(),
    }
}
