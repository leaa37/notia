/** Contratos con `app/src/workflows.rs`: Rust decide todo; acá solo se dibuja. */

export type PortType = 'string' | 'number' | 'integer' | 'boolean' | 'array' | 'object' | 'image'
export type NodeKind = 'script' | 'ai' | 'image'
export type ToolMode = 'none' | 'read' | 'write'

export interface WorkflowsContext {
  libraryId: string
  actorLibraryUserId: string
}

export interface Position {
  x: number
  y: number
}

export interface PortSpec {
  name: string
  type: PortType
  required?: boolean
  description?: string
}

export interface AiNodeConfig {
  prompt: string
  agent?: string
  tools: ToolMode
  inputs: PortSpec[]
  outputs: PortSpec[]
  branches?: string[]
}

export interface ImageNodeConfig {
  prompt: string
  aspect?: string
  width?: number
  height?: number
  saveTo?: string
  inputs?: PortSpec[]
}

export interface WorkflowNode {
  id: string
  kind: NodeKind
  script?: string
  position: Position
  timeoutSeconds?: number
  ai?: AiNodeConfig
  image?: ImageNodeConfig
  values: Record<string, unknown>
}

export interface PortRef {
  node: string
  port: string
}

export interface WorkflowEdge {
  from: PortRef
  to: PortRef
}

export interface Workflow {
  version: number
  name: string
  description: string
  inputs: PortSpec[]
  outputs: PortSpec[]
  nodes: WorkflowNode[]
  edges: WorkflowEdge[]
  inputPosition?: Position
  outputPosition?: Position
}

/** Un puerto como lo arma Rust para un nodo (`type` incluye `any` y `control`). */
export interface Port {
  name: string
  type: string
  required: boolean
  description: string
}

export interface NodePorts {
  inputs: Port[]
  outputs: Port[]
}

export interface Issue {
  node?: string
  port?: string
  message: string
}

export interface Validation {
  valid: boolean
  errors: Issue[]
  warnings: Issue[]
  readOnly: boolean
  order: string[]
  ports: Record<string, NodePorts>
  /** Qué tipos de entrada acepta cada tipo de salida; lo decide Rust. */
  compatibility: Record<string, string[]>
}

export interface WorkflowDetail {
  workflow: Workflow
  validation: Validation
}

export type RunStatus = 'running' | 'completed' | 'failed' | 'stopped' | 'cancelled'
export type NodeStatus = 'pending' | 'running' | 'done' | 'skipped' | 'failed'

export interface LastRun {
  id: string
  status: RunStatus
  statusLabel: string
  startedMs: number
  finishedMs?: number
}

export interface WorkflowCard {
  name: string
  file: string
  description: string
  inputs: PortSpec[]
  outputs: PortSpec[]
  readOnly: boolean
  valid: boolean
  usesImages: boolean
  error?: string
  nodeCount: number
  lastRun?: LastRun
}

export interface WorkflowList {
  workflows: WorkflowCard[]
  unreadable: string[]
  canRun: boolean
  runUnavailable?: string
}

export interface PaletteScript {
  name: string
  description: string
  readOnly: boolean
  inputs: Port[]
  outputs: Port[]
}

export interface Palette {
  scripts: PaletteScript[]
  image: { available: boolean; reason?: string }
  agents: string[]
  toolModes: { id: ToolMode; label: string }[]
  aspects: string[]
  types: PortType[]
  canRun: boolean
  runUnavailable?: string
}

export interface NodeRun {
  id: string
  status: NodeStatus
  startedMs?: number
  finishedMs?: number
  outputs?: Record<string, unknown>
  error?: string
  branch?: string
  stopped?: string
  skipped?: string
}

export interface RunView {
  id: string
  workflow: string
  trigger: 'chat' | 'action' | 'task' | 'manual'
  status: RunStatus
  startedMs: number
  finishedMs?: number
  nodes: NodeRun[]
  output?: Record<string, unknown>
  skippedOutputs?: string[]
  error?: string
  stopReason?: string
}

export interface ApprovalView {
  id: string
  node: string
  kind: 'confirmation' | 'plan' | 'clarification'
  title: string
  detail: string
  options: string[]
  /** Espera en la app (no por Telegram ni en una Tarea IA). */
  inApp: boolean
}

export interface RunProgress {
  libraryId: string
  run: RunView
  approval?: ApprovalView
}

export type ApprovalChoice = 'confirm' | 'confirm-all' | 'propose' | 'cancel' | 'answer'

export interface ApprovalAnswer {
  choice: ApprovalChoice
  text?: string
  optionIndex?: number
}

/** Lo que hace la persona en el lienzo: Rust lo aplica y devuelve el workflow. */
export type EditOperation =
  | { type: 'addNode'; kind: NodeKind; script?: string; position: Position }
  | { type: 'removeNode'; node: string }
  | { type: 'moveNode'; node: string; position: Position }
  | { type: 'connect'; from: PortRef; to: PortRef }
  | { type: 'disconnect'; from: PortRef; to: PortRef }
  | { type: 'setValue'; node: string; port: string; text: string }
  | { type: 'setTimeout'; node: string; seconds: number | null }
  | { type: 'setAi'; node: string; config: AiNodeConfig }
  | { type: 'setImage'; node: string; config: ImageNodeConfig }
  | { type: 'setPorts'; node: string; ports: PortSpec[] }
  | { type: 'setDescription'; description: string }

export const INPUT_NODE = '$input'
export const OUTPUT_NODE = '$output'
export const RUN_PORT = '$run'
export const BRANCH_PREFIX = '$branch:'
