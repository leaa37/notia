/** Contratos de Tareas IA tal como los devuelve Rust (`backend_core::ai_tasks::views`). */

export type AiTaskStatus =
  | 'planning'
  | 'running'
  | 'reviewing'
  | 'awaiting-approval'
  | 'waiting'
  | 'completed'
  | 'failed'
  | 'cancelled'
  | 'interrupted'
  | 'paused'

export type AiTaskStepStatus = 'pending' | 'running' | 'waiting' | 'done' | 'failed'

export type AiTaskApprovalKind = 'confirmation' | 'clarification' | 'plan'

export interface AiTasksContext {
  libraryId: string
  actorLibraryUserId: string
}

export interface AiTaskCard {
  id: string
  title: string
  status: AiTaskStatus
  statusLabel: string
  phaseLabel: string
  doneSteps: number
  totalSteps: number
  origin: 'app' | 'telegram'
  originLabel: string
  approveAll: boolean
  needsYou: boolean
  createdLabel: string
  updatedLabel: string
}

export interface AiTaskStepView {
  id: string
  number: number
  roundLabel: string
  title: string
  detail: string
  status: AiTaskStepStatus
  statusLabel: string
  /** El agente de `.agent/promps` que hace el paso en lugar del Ejecutor. */
  agentLabel: string | null
  report: string | null
  /** Lo que hizo antes de cada espera y cómo terminó cada una. */
  notes: string[]
  /** Lo que la persona le indicó al agente sobre este paso. */
  guidance: string[]
  /** La tarea se pausa al llegar a este paso. */
  pauseBefore: boolean
  /** El paso falta: se puede marcar para pausar antes. */
  canPauseBefore: boolean
  timeLabel: string | null
}

/** Qué espera una tarea en estado «Esperando» (`views::AiTaskWaitView`). */
export interface AiTaskWaitView {
  reason: string
  kindLabel: string
  sinceLabel: string
  nextLabel: string | null
  deadlineLabel: string
  error: string | null
}

export interface AiTaskReviewView {
  number: number
  approved: boolean
  verdictLabel: string
  feedback: string
  timeLabel: string
}

export interface AiTaskApprovalView {
  id: string
  kind: AiTaskApprovalKind
  heading: string
  title: string
  detail: string
  options: string[]
}

/** Un nodo del flujo: su id en el diagrama y cómo lo nombra el chat lateral. */
export interface AiTaskNodeView {
  id: string
  label: string
}

export interface AiTaskDetail extends AiTaskCard {
  goal: string
  steps: AiTaskStepView[]
  reviews: AiTaskReviewView[]
  pending: AiTaskApprovalView | null
  wait: AiTaskWaitView | null
  result: string | null
  error: string | null
  /** El flujo de la tarea como diagrama Mermaid, armado por Rust. */
  workflow: string
  /** Las partes del flujo de las que puede hablar el chat lateral, con su nombre. */
  nodes: AiTaskNodeView[]
  /** Lo que la persona les indicó a los agentes sobre toda la tarea. */
  guidance: string[]
  canCancel: boolean
  /** Un agente la trabaja: «Pausar» la detiene donde está. */
  canPause: boolean
  canResume: boolean
  /** «Reanudar» o «Seguir sin esperar». */
  resumeLabel: string
  expiresLabel: string
}

export type AiTaskAnswerChoice = 'confirm' | 'confirm-all' | 'propose' | 'cancel' | 'answer'

export interface AiTaskAnswer {
  choice: AiTaskAnswerChoice
  text?: string
  optionIndex?: number
}

export type AiTaskPhase = 'planner' | 'executor' | 'review'

/** El thinking de la fase que corre ahora, como llegó hasta el momento (`views::thinking`). */
export interface AiTaskThinking {
  requestId: string
  phase: AiTaskPhase
  stepId: string | null
  label: string
  text: string
  sequence: number
  /** Cuánto del final del texto se muestra. */
  maxChars: number
}
