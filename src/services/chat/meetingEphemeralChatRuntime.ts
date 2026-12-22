import type { StoredChatMessage } from './chatDocumentStorage'
import { startChatTurn, type ChatTurnHandlers } from './aiChatRuntime'
import { loadSelectedAgentPromptFileName } from '../ai/agentPromptRuntime'
import type { AiPreferences } from '../preferences/aiSettingsStorage'
import type { NotiaLibrary } from '../../types/notia'
import type { AgentProgressEvent } from '../../types/ai/agentContracts'

export interface MeetingEphemeralChatReplyInput {
  aiPreferences: AiPreferences
  library: NotiaLibrary
  transcript: string
  prompt: string
  previousMessages: StoredChatMessage[]
  signal: AbortSignal
  onMessageDelta?: (delta: string) => void
  /** Lo que la IA va pensando, para el recuadro de progreso del hilo. */
  onThinkingDelta?: (delta: string) => void
  onAgentProgress?: (event: AgentProgressEvent) => void
  /** Show the agent's questions, confirmations and plans in the chat's thread. */
  prompts: Pick<ChatTurnHandlers, 'requestClarification' | 'requestConfirmation' | 'requestExecutionPlanApproval'>
}

/**
 * Asks about the live Meeting transcript. The backend composes the question
 * with the transcript and runs it without memory; the agent's questions,
 * confirmations and plans are answered in the chat's own thread.
 */
export async function runMeetingEphemeralChatReply(
  input: MeetingEphemeralChatReplyInput,
): Promise<string> {
  const turn = startChatTurn({
    libraryId: input.library.id,
    mode: 'meeting',
    preferences: input.aiPreferences,
    message: input.prompt,
    context: input.transcript,
    promptName: await loadSelectedAgentPromptFileName(input.library.id),
    chat: { kind: 'transient', messages: input.previousMessages },
  }, {
    onMessageDelta: input.onMessageDelta,
    onThinkingDelta: input.onThinkingDelta,
    onAgentProgress: input.onAgentProgress,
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
