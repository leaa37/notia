import { useEffect, useRef, useState, useSyncExternalStore, type FormEvent, type KeyboardEvent } from 'react'
import { Bot, Send, Waypoints, X } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import { ChatThread } from '../../../components/notia/views/chat/ChatThread'
import { useAgentTurnPrompts } from '../../../components/notia/views/chat/useAgentTurnPrompts'
import { describeAiFeedbackError } from '../../../services/ai/aiFeedbackRuntime'
import type { StoredChatMessage } from '../../../services/chat/chatDocumentStorage'
import type { AiPreferences } from '../../../services/preferences/aiSettingsStorage'
import type { NotiaLibrary } from '../../../types/notia'
import { getWorkflowChatFocus, notifyWorkflowChanged, subscribeWorkflowChatFocus } from '../services/workflowChatFocus'
import { runWorkflowChatReply } from '../services/workflowChatRuntime'

interface WorkflowEphemeralChatProps {
  aiPreferences: AiPreferences
  library: NotiaLibrary | null
  onClose: () => void
}

/**
 * «Pedirle a la IA» del editor de workflows: habla del workflow abierto,
 * escribe los scripts que falten y lo cambia con su confirmación. No se
 * guarda: abrir otro workflow lo empieza de nuevo.
 */
export function WorkflowEphemeralChat({ aiPreferences, library, onClose }: WorkflowEphemeralChatProps) {
  const focus = useSyncExternalStore(subscribeWorkflowChatFocus, getWorkflowChatFocus, getWorkflowChatFocus)
  const name = focus && library && focus.libraryId === library.id ? focus.name : null
  return (
    <main className="notia-main notia-chat-view">
      <section className="notia-chat-shell">
        <div className="notia-chat-layout">
          <section className="notia-chat-main">
            <Conversation key={name ?? 'none'} aiPreferences={aiPreferences} library={library} name={name} onClose={onClose} />
          </section>
        </div>
      </section>
    </main>
  )
}

function Conversation({ aiPreferences, library, name, onClose }: { aiPreferences: AiPreferences; library: NotiaLibrary | null; name: string | null; onClose: () => void }) {
  const [messages, setMessages] = useState<StoredChatMessage[]>([])
  const [draft, setDraft] = useState('')
  const [streamingMessage, setStreamingMessage] = useState('')
  const [streamingThinking, setStreamingThinking] = useState('')
  const [isSubmitting, setIsSubmitting] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const abortControllerRef = useRef<AbortController | null>(null)
  const threadRef = useRef<HTMLDivElement | null>(null)
  const prompts = useAgentTurnPrompts(() => setStreamingMessage(''))
  const { awaitingClarification } = prompts

  useEffect(() => () => abortControllerRef.current?.abort(), [])
  useEffect(() => {
    const thread = threadRef.current
    if (thread) thread.scrollTop = thread.scrollHeight
  }, [messages, streamingMessage, streamingThinking, prompts.threadProps.pendingAgentConfirmation, prompts.threadProps.pendingAgentQuestion])

  const submit = async () => {
    const prompt = draft.trim()
    if (!prompt) return
    if (prompts.answerClarification(prompt)) {
      setDraft('')
      return
    }
    if (isSubmitting || !name || !library) return
    const previousMessages = messages
    const controller = new AbortController()
    abortControllerRef.current = controller
    setMessages((current) => [...current, { role: 'user', content: prompt }])
    setDraft('')
    setStreamingMessage('')
    setStreamingThinking('')
    setError(null)
    setIsSubmitting(true)
    try {
      const outcome = await runWorkflowChatReply({
        aiPreferences,
        library,
        workflow: name,
        prompt,
        previousMessages,
        signal: controller.signal,
        onMessageDelta: (delta) => setStreamingMessage((current) => current + delta),
        onThinkingDelta: (delta) => setStreamingThinking((current) => current + delta),
        prompts: prompts.handlers,
      })
      setMessages((current) => [...current, { role: 'assistant', content: outcome.answer }])
      // The editor reloads the workflow from its file.
      if (outcome.dataChanged) notifyWorkflowChanged()
    } catch (submitError) {
      setError(controller.signal.aborted ? 'Consulta cancelada.' : describeAiFeedbackError(submitError, 'No se pudo consultar el workflow.'))
    } finally {
      if (abortControllerRef.current === controller) abortControllerRef.current = null
      setStreamingMessage('')
      setStreamingThinking('')
      setIsSubmitting(false)
    }
  }

  const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    void submit()
  }

  const handleKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault()
      void submit()
    }
  }

  const disabled = !name || (isSubmitting && !awaitingClarification)

  return (
    <>
      <header className="notia-meeting-chat-header">
        <div>
          <strong>{name ? `Workflow ${name}` : 'Pedirle a la IA'}</strong>
          <span>{name ? 'Cambios con confirmación' : 'Abrí un workflow en Workflows.'}</span>
        </div>
        <span className="notia-meeting-chat-ephemeral">Efímero · no se guarda</span>
        <NotiaButton type="button" variant="ghost" size="icon" onClick={onClose} aria-label="Cerrar el chat">
          <X size={16} />
        </NotiaButton>
      </header>

      {messages.length === 0 && !isSubmitting ? (
        <section className="notia-chat-thread" aria-live="polite">
          <div className="notia-chat-empty">
            <Waypoints size={18} />
            <strong>{name ? 'Pedile un cambio al workflow' : 'Elegí un workflow'}</strong>
            <p>{name
              ? 'Por ejemplo: «agregá un paso que mande el total por Telegram». La IA escribe los scripts que falten y te muestra el diagrama y los cambios antes de guardar.'
              : 'Abrí un workflow en el panel Workflows para hablar de él. Para crear uno nuevo, pedíselo al asistente en el chat.'}</p>
          </div>
        </section>
      ) : (
        <ChatThread
          messages={messages}
          isSubmitting={isSubmitting}
          isChatLoading={false}
          isCheckingAiHealth={false}
          aiAvailabilityMessage={null}
          selectedChatFilePath={null}
          showHistoryPanel={false}
          streamingThinking={streamingThinking}
          streamingAssistantMessage={streamingMessage}
          {...prompts.threadProps}
          threadRef={threadRef}
        />
      )}

      {error ? <div className="notia-meeting-chat-error" role="alert">{error}</div> : null}
      <form className="notia-chat-composer" onSubmit={handleSubmit}>
        <div className="notia-chat-context-indicator">
          <Bot size={16} />
          <span>{name ?? 'Sin workflow abierto'}</span>
        </div>
        <div className="notia-chat-composer-field">
          <textarea
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={handleKeyDown}
            disabled={disabled}
            placeholder={awaitingClarification ? 'Respondé al asistente…' : 'Ej.: «agregá un paso que mande el total por Telegram»'}
            aria-label="Pedido sobre el workflow"
          />
        </div>
        <div className="notia-chat-composer-footer">
          <span>Enter para enviar · Shift+Enter para nueva línea</span>
          <div className="notia-chat-composer-actions">
            {isSubmitting ? (
              <NotiaButton type="button" variant="ghost" size="icon" onClick={() => abortControllerRef.current?.abort()} aria-label="Cancelar respuesta">
                <X size={18} />
              </NotiaButton>
            ) : null}
            <NotiaButton type="submit" variant="primary" size="icon" disabled={disabled || !draft.trim()} aria-label={awaitingClarification ? 'Enviar respuesta' : 'Enviar pedido'}>
              <Send size={18} />
            </NotiaButton>
          </div>
        </div>
      </form>
    </>
  )
}
