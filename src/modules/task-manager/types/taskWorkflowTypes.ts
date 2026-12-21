/**
 * Workflows as the Rust backend projects them
 * (`backend-core/src/task_workflow.rs`). The interface draws these values
 * and sends what the person touched; it never decides the next step.
 */

export interface TaskWorkflowBranch {
  label: string
  /** Null ends the workflow. */
  next: string | null
}

export type TaskWorkflowNodeKind = 'step' | 'decision'

export interface TaskWorkflowNode {
  id: string
  type: TaskWorkflowNodeKind
  label: string
  /** Next step of a `step`; nothing ends the workflow. */
  next?: string | null
  /** Branches of a `decision`. */
  branches?: TaskWorkflowBranch[]
}

/** A reusable workflow of the library, with the JSON of the Obsidian plugin. */
export interface TaskWorkflow {
  /** Empty in a new template: Rust derives it from the name. */
  id: string
  name: string
  /** Empty: the first node. */
  start: string
  nodes: TaskWorkflowNode[]
}

export type TaskWorkflowStatus = 'none' | 'missing' | 'lost' | 'active' | 'finished'

/** Short form of a task's workflow, for its row and card. */
export interface TaskWorkflowChipData {
  workflowId: string
  name: string
  status: TaskWorkflowStatus
  /** Step it is on, «Terminado» or what is wrong. */
  step: string
}

export interface TaskWorkflowNodeView {
  id: string
  /** Id of the node in the diagram. */
  graphId: string
  label: string
  kind: TaskWorkflowNodeKind
  status: 'done' | 'current' | 'next' | 'pending'
  /** What touching it does. */
  actionLabel: string
}

/** The workflow panel of a task (`task_manager_workflow_view`). */
export interface TaskWorkflowView {
  taskPath: string
  taskTitle: string
  status: TaskWorkflowStatus
  workflowId: string | null
  name: string
  message: string
  currentLabel: string | null
  /** Question of the current decision. */
  question: string | null
  /** Mermaid source; empty without a template. */
  graph: string
  nodes: TaskWorkflowNodeView[]
  actions: Array<{ label: string; branch: string | null }>
  /** Newest first. */
  history: Array<{ action: 'complete' | 'decision' | 'jump'; title: string; detail: string; when: string }>
  templates: Array<{ id: string; name: string }>
}

/** What the editor shows of the template being edited. */
export interface TaskWorkflowPreview {
  /** Why it cannot be saved yet; empty, it can. */
  problems: string[]
  graph: string
}
