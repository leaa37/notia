//! What the Workflows panel and the agent see of the workflows: the list,
//! the palette of nodes the editor offers and the form a workflow's inputs
//! ask for.

use serde::Serialize;

use super::validate::{Availability, Catalog, Port, PortKind, Validation};
use super::{PortSpec, ToolMode, Workflow};
use crate::agent_scripts::AgentScript;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowSummary {
    pub name: String,
    pub file: String,
    pub description: String,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    pub read_only: bool,
    pub valid: bool,
    pub uses_images: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub node_count: usize,
}

pub fn summary(workflow: &Workflow, validation: &Validation) -> WorkflowSummary {
    WorkflowSummary {
        name: workflow.name.clone(),
        file: super::workflow_path(&workflow.name),
        description: workflow.description.clone(),
        inputs: workflow.inputs.clone(),
        outputs: workflow.outputs.clone(),
        read_only: validation.read_only,
        valid: validation.valid,
        uses_images: workflow.uses_images(),
        error: validation.first_error(),
        node_count: workflow.nodes.len(),
    }
}

/// The last run of a workflow, for its card.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastRun {
    pub id: String,
    pub status: super::run::RunStatus,
    pub status_label: &'static str,
    pub started_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowCard {
    #[serde(flatten)]
    pub summary: WorkflowSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<LastRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaletteScript {
    pub name: String,
    pub description: String,
    pub read_only: bool,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PaletteImage {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Choice {
    pub id: &'static str,
    pub label: &'static str,
}

/// What the editor offers: the scripts with their ports, the AI and Image
/// nodes, the agents an AI node may use, its tool modes and the aspects
/// of an image.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Palette {
    pub scripts: Vec<PaletteScript>,
    pub image: PaletteImage,
    pub agents: Vec<String>,
    pub tool_modes: Vec<Choice>,
    pub aspects: Vec<&'static str>,
    pub types: Vec<&'static str>,
    /// Whether this device runs workflows (never Android), and why not.
    pub can_run: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_unavailable: Option<String>,
}

/// What «Pedirle a la IA» in the editor tells the agent about the
/// workflow on screen.
pub fn chat_context(workflow: &Workflow, validation: &Validation) -> String {
    let nodes = workflow
        .nodes
        .iter()
        .map(|node| match node.kind {
            super::NodeKind::Script => format!("- {} (script {})", node.id, node.script.as_deref().unwrap_or("?")),
            super::NodeKind::Ai => format!("- {} (nodo IA)", node.id),
            super::NodeKind::Image => format!("- {} (nodo Imagen)", node.id),
        })
        .collect::<Vec<_>>();
    let nodes = if nodes.is_empty() { "(todavía sin nodos)".to_string() } else { nodes.join("\n") };
    let state = if validation.valid { "Es válido.".to_string() } else { format!("Tiene errores:\n{}", validation.errors_text()) };
    format!(
        "La persona está en el editor del workflow «{}» ({}) y te pide un cambio o una explicación. Nodos:\n{nodes}\n{state}\nLeelo entero con get_workflow antes de cambiarlo; escribí con save_agent_script los scripts que falten (con outputs declarados) y guardá el workflow completo con save_workflow, manteniendo sus nodos y sus posiciones salvo que el pedido diga otra cosa. Al confirmar, el editor se recarga desde el archivo.",
        workflow.name,
        super::workflow_path(&workflow.name)
    )
}

fn script_ports(script: &AgentScript) -> (Vec<Port>, Vec<Port>) {
    let workflow = Workflow {
        nodes: vec![super::Node {
            id: "n".into(),
            kind: super::NodeKind::Script,
            script: Some(script.name.clone()),
            position: Default::default(),
            timeout_seconds: None,
            ai: None,
            image: None,
            values: Default::default(),
        }],
        ..Workflow::empty("palette")
    };
    let catalog = Catalog { scripts: std::slice::from_ref(script), agents: &[], images: Availability::Available };
    let ports = super::validate::node_ports(&workflow, "n", &catalog);
    (
        ports.inputs.into_iter().filter(|port| port.port_kind != PortKind::Control).collect(),
        ports.outputs,
    )
}

pub fn palette(catalog: &Catalog, run_unavailable: Option<&str>) -> Palette {
    Palette {
        scripts: catalog
            .scripts
            .iter()
            .map(|script| {
                let (inputs, outputs) = script_ports(script);
                PaletteScript { name: script.name.clone(), description: script.description.clone(), read_only: script.read_only, inputs, outputs }
            })
            .collect(),
        image: match catalog.images {
            Availability::Available => PaletteImage { available: true, reason: None },
            Availability::Unavailable(reason) => PaletteImage { available: false, reason: Some(reason.to_string()) },
        },
        agents: catalog.agents.to_vec(),
        tool_modes: [ToolMode::None, ToolMode::Read, ToolMode::Write]
            .into_iter()
            .map(|mode| Choice {
                id: match mode {
                    ToolMode::None => "none",
                    ToolMode::Read => "read",
                    ToolMode::Write => "write",
                },
                label: mode.label(),
            })
            .collect(),
        aspects: crate::image_generation::aspect_names(),
        types: crate::agent_scripts::ParameterKind::ALL.iter().map(|kind| kind.id()).collect(),
        can_run: run_unavailable.is_none(),
        run_unavailable: run_unavailable.map(str::to_string),
    }
}
