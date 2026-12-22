import { useRef, useState } from 'react'
import type { ChatTurnHandlers } from '../../../../services/chat/aiChatRuntime'
import type { TaskExecutionStep } from '../../../../services/chat/chatAgentTypes'
import type { AgentConfirmationDecision, MutationPreview } from '../../../../types/ai/agentContracts'

type PlanDecision = { approved: boolean; steps?: TaskExecutionStep[]; suggestion?: string; approveAll?: boolean }
type PendingQuestion = { question: string; choices: string[] }

const ALTERNATIVE_QUESTION = '¿Qué querés que haga en su lugar?'
const PLAN_CHANGES_QUESTION = '¿Qué cambios querés hacerle al TO-DO?'

/**
 * The agent's questions, confirmations and plans of an ephemeral chat, shown
 * in its thread as in the app's chat. The backend asks; this keeps what is
 * pending on screen and sends the person's answer back. `onPrompt` runs when
 * a new prompt appears (for example, to clear the streamed text).
 */
export function useAgentTurnPrompts(onPrompt: () => void = () => undefined) {
  const [pendingQuestion, setPendingQuestion] = useState<PendingQuestion | null>(null)
  const [pendingConfirmation, setPendingConfirmation] = useState<string | null>(null)
  const [pendingPreview, setPendingPreview] = useState<MutationPreview | null>(null)
  const [pendingHunkIds, setPendingHunkIds] = useState<string[]>([])
  const [executionPlan, setExecutionPlan] = useState<TaskExecutionStep[]>([])
  const [awaitingPlanApproval, setAwaitingPlanApproval] = useState(false)
  const clarificationResolverRef = useRef<((answer: string) => void) | null>(null)
  const confirmationResolverRef = useRef<((decision: AgentConfirmationDecision) => void) | null>(null)
  const planResolverRef = useRef<((decision: PlanDecision) => void) | null>(null)

  /** Asks in the thread and hands the composer's next text to `resolve`. */
  const askInThread = (question: string, resolve: (answer: string) => void) => {
    setPendingQuestion({ question, choices: [] })
    clarificationResolverRef.current = (answer) => {
      clarificationResolverRef.current = null
      setPendingQuestion(null)
      resolve(answer)
    }
  }

  const requestClarification: NonNullable<ChatTurnHandlers['requestClarification']> = (question, signal, choices = []) => new Promise<string>((resolve, reject) => {
    const handleAbort = () => {
      clarificationResolverRef.current = null
      setPendingQuestion(null)
      reject(new Error('Se canceló la aclaración solicitada por el agente.'))
    }
    signal.addEventListener('abort', handleAbort, { once: true })
    clarificationResolverRef.current = (answer) => {
      signal.removeEventListener('abort', handleAbort)
      clarificationResolverRef.current = null
      setPendingQuestion(null)
      resolve(answer)
    }
    setPendingQuestion({ question, choices })
    onPrompt()
  })

  const requestConfirmation: NonNullable<ChatTurnHandlers['requestConfirmation']> = (question, signal, preview) => new Promise<boolean | AgentConfirmationDecision>((resolve, reject) => {
    const handleAbort = () => {
      confirmationResolverRef.current = null
      clarificationResolverRef.current = null
      setPendingQuestion(null)
      setPendingConfirmation(null)
      setPendingPreview(null)
      setPendingHunkIds([])
      reject(new Error('Se canceló la confirmación solicitada por el agente.'))
    }
    signal.addEventListener('abort', handleAbort, { once: true })
    confirmationResolverRef.current = (decision) => {
      signal.removeEventListener('abort', handleAbort)
      confirmationResolverRef.current = null
      setPendingConfirmation(null)
      setPendingPreview(null)
      setPendingHunkIds([])
      resolve(preview ? decision : decision.accepted)
    }
    setPendingConfirmation(question)
    setPendingPreview(preview ?? null)
    setPendingHunkIds(preview?.hunks.filter((hunk) => hunk.status !== 'rejected').map((hunk) => hunk.id) ?? [])
    onPrompt()
  })

  const requestExecutionPlanApproval: NonNullable<ChatTurnHandlers['requestExecutionPlanApproval']> = (steps, signal) => new Promise<PlanDecision>((resolve, reject) => {
    const handleAbort = () => {
      planResolverRef.current = null
      clarificationResolverRef.current = null
      setAwaitingPlanApproval(false)
      setExecutionPlan([])
      setPendingQuestion(null)
      reject(new Error('Se canceló la aprobación del plan del agente.'))
    }
    signal.addEventListener('abort', handleAbort, { once: true })
    planResolverRef.current = (decision) => {
      signal.removeEventListener('abort', handleAbort)
      planResolverRef.current = null
      setAwaitingPlanApproval(false)
      setExecutionPlan([])
      resolve(decision)
    }
    setExecutionPlan(steps)
    setAwaitingPlanApproval(true)
    onPrompt()
  })

  /** Hands the composer's text to a pending question; false when nothing is asked. */
  const answerClarification = (text: string): boolean => {
    const resolve = clarificationResolverRef.current
    if (!resolve) return false
    resolve(text.trim())
    return true
  }

  // A question is on screen exactly while its answer is awaited.
  const awaitingClarification = pendingQuestion !== null

  /** The props of `ChatThread` that show and answer the pending prompt. */
  const threadProps = {
    pendingAgentQuestion: pendingQuestion,
    pendingAgentConfirmation: pendingConfirmation,
    pendingAgentPreview: pendingPreview,
    pendingAgentHunkIds: pendingHunkIds,
    agentExecutionPlan: executionPlan,
    awaitingAgentExecutionPlanApproval: awaitingPlanApproval,
    onApproveAgentExecutionPlan: (steps?: TaskExecutionStep[]) => planResolverRef.current?.({ approved: true, steps }),
    onApproveAllAgentExecutionPlan: (steps?: TaskExecutionStep[]) => planResolverRef.current?.({ approved: true, steps, approveAll: true }),
    onCancelAgentExecutionPlan: () => planResolverRef.current?.({ approved: false }),
    onSuggestAgentExecutionPlanChanges: () => {
      const planResolver = planResolverRef.current
      if (!planResolver) return
      setAwaitingPlanApproval(false)
      askInThread(PLAN_CHANGES_QUESTION, (suggestion) => planResolver({ approved: false, suggestion }))
    },
    onConfirmAgentAction: () => confirmationResolverRef.current?.({ accepted: true, hunkIds: pendingHunkIds }),
    onConfirmAllAgentActions: () => confirmationResolverRef.current?.({ accepted: true, hunkIds: pendingHunkIds, approveAll: true }),
    onDeclineAgentAction: () => confirmationResolverRef.current?.({ accepted: false }),
    onProposeAgentAlternative: () => {
      const confirmationResolver = confirmationResolverRef.current
      if (!confirmationResolver) return
      setPendingConfirmation(null)
      setPendingPreview(null)
      askInThread(ALTERNATIVE_QUESTION, (suggestion) => confirmationResolver({ accepted: false, suggestion }))
    },
    onToggleAgentHunk: (hunkId: string) => {
      setPendingHunkIds((current) => current.includes(hunkId)
        ? current.filter((id) => id !== hunkId)
        : [...current, hunkId])
    },
    onSelectAgentClarificationOption: (choice: string) => clarificationResolverRef.current?.(choice),
  }

  return {
    handlers: { requestClarification, requestConfirmation, requestExecutionPlanApproval },
    threadProps,
    awaitingClarification,
    answerClarification,
  }
}
