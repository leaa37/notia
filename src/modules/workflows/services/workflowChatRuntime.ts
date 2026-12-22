import { startChatTurn, type ChatTurnHandlers } from '../../../services/chat/aiChatRuntime'
import type { StoredChatMessage } from '../../../services/chat/chatDocumentStorage'
import { loadSelectedAgentPromptFileName } from '../../../services/ai/agentPromptRuntime'
import type { AiPreferences } from '../../../services/preferences/aiSettingsStorage'
import type { NotiaLibrary } from '../../../types/notia'

export interface WorkflowChatReplyInput {
  aiPreferences: AiPreferences
  library: NotiaLibrary
  workflow: string
  prompt: string
  previousMessages: StoredChatMessage[]
  signal: AbortSignal
  onMessageDelta?: (delta: string) => void
  /** Lo que la IA va pensando, para el recuadro de progreso del hilo. */
  onThinkingDelta?: (delta: string) => void
  /** Las confirmaciones de save_agent_script y save_workflow, en el hilo. */
  prompts: Pick<ChatTurnHandlers, 'requestClarification' | 'requestConfirmation' | 'requestExecutionPlanApproval'>
}

/**
 * Un turno de «Pedirle a la IA» en el editor. Manda solo el nombre del
 * workflow: Rust lo lee, arma el contexto y corre el agente sin guardar la
 * conversación ni usar memoria. Devuelve la respuesta y si cambió datos.
 */
export async function runWorkflowChatReply(input: WorkflowChatReplyInput): Promise<{ answer: string; dataChanged: boolean }> {
  const turn = startChatTurn({
    libraryId: input.library.id,
    mode: 'workflow',
    preferences: input.aiPreferences,
    message: input.prompt,
    workflow: input.workflow,
    promptName: await loadSelectedAgentPromptFileName(input.library.id),
    chat: { kind: 'transient', messages: input.previousMessages },
  }, {
    onMessageDelta: input.onMessageDelta,
    onThinkingDelta: input.onThinkingDelta,
    ...input.prompts,
  })
  if (input.signal.aborted) turn.abort()
  input.signal.addEventListener('abort', turn.abort, { once: true })
  try {
    const outcome = await turn.promise
    return { answer: outcome.answer, dataChanged: outcome.dataChanged }
  } finally {
    input.signal.removeEventListener('abort', turn.abort)
  }
}
