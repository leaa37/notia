import type { TaskWorkflow, TaskWorkflowNode, TaskWorkflowNodeKind } from '../../types/taskWorkflowTypes'

/*
 * Edits of the template on the screen, before it is sent. They only keep its
 * arrows pointing somewhere while steps are added and removed; Rust decides
 * whether the template is valid.
 */

export const EMPTY_WORKFLOW: TaskWorkflow = { id: '', name: '', start: '', nodes: [] }

function freeNodeId(nodes: readonly TaskWorkflowNode[]): string {
  const taken = new Set(nodes.map((node) => node.id))
  let number = nodes.length + 1
  while (taken.has(`paso-${number}`)) number += 1
  return `paso-${number}`
}

export function updateNode(workflow: TaskWorkflow, id: string, values: Partial<TaskWorkflowNode>): TaskWorkflow {
  return { ...workflow, nodes: workflow.nodes.map((node) => (node.id === id ? { ...node, ...values } : node)) }
}

/** Adds a node at the end; the last step, when it ended the workflow, goes on to it. */
export function addNode(workflow: TaskWorkflow, kind: TaskWorkflowNodeKind): TaskWorkflow {
  const id = freeNodeId(workflow.nodes)
  const last = workflow.nodes[workflow.nodes.length - 1]
  const linked = last?.type === 'step' && !last.next ? updateNode(workflow, last.id, { next: id }) : workflow
  const node: TaskWorkflowNode = kind === 'step'
    ? { id, type: 'step', label: '', next: null }
    : { id, type: 'decision', label: '', branches: [{ label: 'Sí', next: null }, { label: 'No', next: null }] }
  return { ...linked, start: linked.start || linked.nodes[0]?.id || id, nodes: [...linked.nodes, node] }
}

/** Removes a node; what led to it goes on to where it led. */
export function removeNode(workflow: TaskWorkflow, id: string): TaskWorkflow {
  const removed = workflow.nodes.find((node) => node.id === id)
  const after = removed?.type === 'step' && removed.next !== id ? removed.next ?? null : null
  const redirect = (next: string | null | undefined) => (next === id ? after : next ?? null)
  const nodes = workflow.nodes.filter((node) => node.id !== id).map((node) => (
    node.type === 'step'
      ? { ...node, next: redirect(node.next) === node.id ? null : redirect(node.next) }
      : { ...node, branches: (node.branches ?? []).map((branch) => ({ ...branch, next: redirect(branch.next) })) }
  ))
  return { ...workflow, start: workflow.start === id ? after ?? nodes[0]?.id ?? '' : workflow.start, nodes }
}

/** Swaps a node with its neighbour: the order of the list, not the arrows. */
export function moveNode(workflow: TaskWorkflow, index: number, step: -1 | 1): TaskWorkflow {
  const target = index + step
  if (!workflow.nodes[index] || !workflow.nodes[target]) return workflow
  const nodes = [...workflow.nodes]
  ;[nodes[index], nodes[target]] = [nodes[target], nodes[index]]
  return { ...workflow, nodes }
}

/** Step ↔ decision, keeping where it led as the first branch. */
export function setNodeKind(workflow: TaskWorkflow, id: string, kind: TaskWorkflowNodeKind): TaskWorkflow {
  const node = workflow.nodes.find((candidate) => candidate.id === id)
  if (!node || node.type === kind) return workflow
  return updateNode(workflow, id, kind === 'decision'
    ? { type: kind, next: undefined, branches: [{ label: 'Sí', next: node.next ?? null }, { label: 'No', next: null }] }
    : { type: kind, branches: undefined, next: node.branches?.[0]?.next ?? null })
}
