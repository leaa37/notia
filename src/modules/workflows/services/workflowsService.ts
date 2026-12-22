import { callBackend, subscribeBackend, type Unsubscribe } from '../../../services/transport'
import type { NotiaLibrary } from '../../../types/notia'
import type {
  ApprovalAnswer,
  EditOperation,
  Palette,
  RunProgress,
  RunView,
  Workflow,
  WorkflowDetail,
  WorkflowList,
  WorkflowsContext,
} from '../types/workflowsTypes'

/** Eventos que emite Rust: un workflow guardado o borrado, y el avance de una corrida. */
export const WORKFLOWS_CHANGED_EVENT = 'notia://workflows-changed'
export const WORKFLOW_RUN_PROGRESS_EVENT = 'notia://workflow-run-progress'

const OWNER_LIBRARY_USER_ID = 'user-owner'

function context(library: NotiaLibrary): WorkflowsContext {
  return { libraryId: library.id, actorLibraryUserId: OWNER_LIBRARY_USER_ID }
}

export function listWorkflows(library: NotiaLibrary): Promise<WorkflowList> {
  return callBackend<WorkflowList>('workflow_list', { context: context(library) })
}

export function getWorkflow(library: NotiaLibrary, name: string): Promise<WorkflowDetail> {
  return callBackend<WorkflowDetail>('workflow_get', { context: context(library), name })
}

export function getWorkflowPalette(library: NotiaLibrary): Promise<Palette> {
  return callBackend<Palette>('workflow_palette', { context: context(library) })
}

export function validateWorkflow(library: NotiaLibrary, definition: Workflow): Promise<WorkflowDetail> {
  return callBackend<WorkflowDetail>('validate_workflow', { context: context(library), definition })
}

/** Aplica un gesto del editor sin guardar. */
export function editWorkflow(library: NotiaLibrary, definition: Workflow, operation: EditOperation): Promise<WorkflowDetail> {
  return callBackend<WorkflowDetail>('workflow_edit', { context: context(library), definition, operation })
}

export function saveWorkflow(library: NotiaLibrary, definition: Workflow): Promise<WorkflowDetail> {
  return callBackend<WorkflowDetail>('workflow_save', { context: context(library), definition })
}

export function createWorkflow(library: NotiaLibrary, name: string): Promise<WorkflowDetail> {
  return callBackend<WorkflowDetail>('workflow_create', { context: context(library), name })
}

export function duplicateWorkflow(library: NotiaLibrary, name: string, newName: string): Promise<WorkflowDetail> {
  return callBackend<WorkflowDetail>('workflow_duplicate', { context: context(library), name, newName })
}

export function deleteWorkflow(library: NotiaLibrary, name: string): Promise<void> {
  return callBackend('workflow_delete', { context: context(library), name })
}

/** Empieza una corrida; su avance llega por `WORKFLOW_RUN_PROGRESS_EVENT`. Devuelve su id. */
export function runWorkflow(library: NotiaLibrary, name: string, inputs: Record<string, unknown>): Promise<string> {
  return callBackend<string>('workflow_run', { context: context(library), name, inputs })
}

export function cancelWorkflowRun(library: NotiaLibrary, runId: string): Promise<void> {
  return callBackend('workflow_cancel', { context: context(library), runId })
}

export function listWorkflowRuns(library: NotiaLibrary, name: string | null): Promise<RunView[]> {
  return callBackend<RunView[]>('workflow_runs', { context: context(library), name })
}

export function getWorkflowRun(library: NotiaLibrary, runId: string): Promise<RunProgress> {
  return callBackend<RunProgress>('workflow_run_get', { context: context(library), runId })
}

export function listWorkflowApprovals(library: NotiaLibrary): Promise<RunProgress[]> {
  return callBackend<RunProgress[]>('workflow_approvals', { context: context(library) })
}

export function answerWorkflowApproval(library: NotiaLibrary, runId: string, approvalId: string, answer: ApprovalAnswer): Promise<void> {
  return callBackend('workflow_answer', { context: context(library), runId, approvalId, answer })
}

/** Una imagen de una corrida, en Base64 (PNG). */
export function getWorkflowImage(library: NotiaLibrary, runId: string, imageId: string): Promise<string> {
  return callBackend<string>('workflow_image', { context: context(library), runId, imageId })
}

export function subscribeToWorkflows(library: NotiaLibrary, listener: () => void): Promise<Unsubscribe> {
  return subscribeBackend(WORKFLOWS_CHANGED_EVENT, (libraryId: unknown) => {
    if (libraryId === library.id) listener()
  })
}

export function subscribeToWorkflowRuns(library: NotiaLibrary, listener: (progress: RunProgress) => void): Promise<Unsubscribe> {
  return subscribeBackend(WORKFLOW_RUN_PROGRESS_EVENT, (value: unknown) => {
    const progress = value as RunProgress | null
    if (progress && progress.libraryId === library.id && progress.run) listener(progress)
  })
}

export function workflowsErrorMessage(reason: unknown): string {
  if (reason && typeof reason === 'object' && 'message' in reason && typeof reason.message === 'string') return reason.message
  if (typeof reason === 'string' && reason.trim()) return reason
  return 'No se pudo completar la operación de Workflows.'
}
