import { startChatTurn, type ChatTurnHandlers } from '../../../services/chat/aiChatRuntime'
import type { StoredChatMessage } from '../../../services/chat/chatDocumentStorage'
import { loadSelectedAgentPromptFileName } from '../../../services/ai/agentPromptRuntime'
import type { AiPreferences } from '../../../services/preferences/aiSettingsStorage'
import type { NotiaLibrary } from '../../../types/notia'

export interface AiTaskChatReplyInput {
  aiPreferences: AiPreferences
  library: NotiaLibrary
  taskId: string
  /** El nodo del flujo que tocó la persona; `null` para toda la tarea. */
  node: string | null
  prompt: string
  previousMessages: StoredChatMessage[]
  signal: AbortSignal
  onMessageDelta?: (delta: string) => void
  /** Lo que la IA va pensando, para el recuadro de progreso del hilo. */
  onThinkingDelta?: (delta: string) => void
  /** Las preguntas, confirmaciones y planes del agente, en el hilo del chat. */
  prompts: Pick<ChatTurnHandlers, 'requestClarification' | 'requestConfirmation' | 'requestExecutionPlanApproval'>
}

/**
 * Un turno del chat lateral de Tareas IA. Manda solo qué tarea y qué parte
 * del flujo: Rust lee la tarea, arma el contexto y corre el agente sin
 * guardar la conversación ni usar memoria.
 */
export async function runAiTaskChatReply(input: AiTaskChatReplyInput): Promise<string> {
  const turn = startChatTurn({
    libraryId: input.library.id,
    mode: 'ai-task',
    preferences: input.aiPreferences,
    message: input.prompt,
    aiTask: { taskId: input.taskId, node: input.node },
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
    return (await turn.promise).answer
  } finally {
    input.signal.removeEventListener('abort', turn.abort)
  }
}
