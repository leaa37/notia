//! The order a workflow's nodes run in and where each input of a node
//! takes its value from: a wire, a fixed value or nothing.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use super::{Edge, PortRef, Workflow, INPUT_NODE, OUTPUT_NODE};

/// The nodes in topological order; among the ones ready at the same time,
/// the one further left (then higher) goes first, as the person reads the
/// canvas. `Err` with the nodes left in a cycle.
pub fn execution_order(workflow: &Workflow) -> Result<Vec<String>, Vec<String>> {
    let ids = workflow.nodes.iter().map(|node| node.id.as_str()).collect::<Vec<_>>();
    let mut pending = ids.iter().map(|id| (*id, 0usize)).collect::<HashMap<_, _>>();
    let mut next = HashMap::<&str, Vec<&str>>::new();
    for edge in &workflow.edges {
        let (from, to) = (edge.from.node.as_str(), edge.to.node.as_str());
        if from == INPUT_NODE || to == OUTPUT_NODE || from == to || !pending.contains_key(from) || !pending.contains_key(to) {
            continue;
        }
        let targets = next.entry(from).or_default();
        if !targets.contains(&to) {
            targets.push(to);
            *pending.get_mut(to).expect("known node") += 1;
        }
    }
    let rank = |id: &str| {
        let node = workflow.node(id).expect("known node");
        (node.position.x, node.position.y, id.to_string())
    };
    let mut ready = ids.iter().copied().filter(|id| pending[id] == 0).collect::<Vec<_>>();
    let mut order = Vec::with_capacity(ids.len());
    while !ready.is_empty() {
        ready.sort_by(|a, b| rank(a).partial_cmp(&rank(b)).unwrap_or(std::cmp::Ordering::Equal));
        let id = ready.remove(0);
        order.push(id.to_string());
        for target in next.get(id).cloned().unwrap_or_default() {
            let count = pending.get_mut(target).expect("known node");
            *count -= 1;
            if *count == 0 {
                ready.push(target);
            }
        }
    }
    if order.len() == ids.len() {
        Ok(order)
    } else {
        Err(ids.into_iter().filter(|id| !order.iter().any(|done| done == id)).map(str::to_string).collect())
    }
}

/// Where an input takes its value from.
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Wire(PortRef),
    Fixed(Value),
}

/// The sources of a node's inputs, by port; `$run` may get several wires.
pub fn sources(workflow: &Workflow, node_id: &str) -> BTreeMap<String, Vec<Source>> {
    let mut sources = BTreeMap::<String, Vec<Source>>::new();
    for Edge { from, to } in workflow.edges.iter().filter(|edge| edge.to.node == node_id) {
        sources.entry(to.port.clone()).or_default().push(Source::Wire(from.clone()));
    }
    if let Some(node) = workflow.node(node_id) {
        for (name, value) in &node.values {
            sources.entry(name.clone()).or_insert_with(|| vec![Source::Fixed(value.clone())]);
        }
    }
    sources
}
