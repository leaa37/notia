import { useEffect, useRef, useState, useSyncExternalStore, type FormEvent, type KeyboardEvent } from 'react'
import { Bot, Send, Workflow, X } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import { ChatThread } from '../../../components/notia/views/chat/ChatThread'
import { useAgentTurnPrompts } from '../../../components/notia/views/chat/useAgentTurnPrompts'
import { describeAiFeedbackError } from '../../../services/ai/aiFeedbackRuntime'
import type { StoredChatMessage } from '../../../services/chat/chatDocumentStorage'
import type { AiPreferences } from '../../../services/preferences/aiSettingsStorage'
import type { NotiaLibrary } from '../../../types/notia'
import { getAiTaskChatFocus, subscribeAiTaskChatFocus, type AiTaskChatFocus } from '../services/aiTaskChatFocus'
import { runAiTaskChatReply } from '../services/aiTaskChatRuntime'

interface AiTaskEphemeralChatProps {
  aiPreferences: AiPreferences
  library: NotiaLibrary | null
  onClose: () => void
  /** Oculto mientras la persona está en otra pestaña: sigue montado y su turno sigue corriendo. */
  hidden?: boolean
}

/**
 * El chat lateral de Tareas IA: habla de la tarea abierta y de la parte del
 * flujo que tocó la persona. No se guarda en disco: abrir otra tarea lo
 * empieza de nuevo. Cambiar de pestaña o cerrar la tarea no lo corta: sigue
 * con la última tarea abierta y su turno sigue corriendo.
 */
export function AiTaskEphemeralChat({ aiPreferences, library, onClose, hidden = false }: AiTaskEphemeralChatProps) {
  const focus = useSyncExternalStore(subscribeAiTaskChatFocus, getAiTaskChatFocus, getAiTaskChatFocus)
  const current = focus && library && focus.libraryId === library.id ? focus : null
  // The last task stays when the view lets go of it (another tab, a reload).
  const [kept, setKept] = useState<AiTaskChatFocus | null>(current)
  if (current && current !== kept) setKept(current)
  const usable = current ?? (kept && library && kept.libraryId === library.id ? kept : null)
  return (
    <main className="notia-main notia-chat-view" hidden={hidden} style={hidden ? { display: 'none' } : undefined}>
      <section className="notia-chat-shell">
        <div className="notia-chat-layout">
          <section className="notia-chat-main">
            <ChatConversation key={usable?.taskId ?? 'none'} aiPreferences={aiPreferences} library={library} focus={usable} onClose={onClose} />
          </section>
        </div>
      </section>
    </main>
  )
}

interface ChatConversationProps {
  aiPreferences: AiPreferences
  library: NotiaLibrary | null
  focus: AiTaskChatFocus | null
  onClose: () => void
}

function ChatConversation({ aiPreferences, library, focus, onClose }: ChatConversationProps) {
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

  // Closing the panel or opening another task ends the turn: the chat is not kept.
  useEffect(() => () => abortControllerRef.current?.abort(), [])
  useEffect(() => {
    const thread = threadRef.current
    if (thread) thread.scrollTop = thread.scrollHeight
  }, [messages, streamingMessage, streamingThinking, prompts.threadProps.pendingAgentConfirmation, prompts.threadProps.pendingAgentQuestion])

  const submit = async () => {
    const prompt = draft.trim()
    if (!prompt) return
    // While the agent waits for an answer, the composer answers it.
    if (prompts.answerClarification(prompt)) {
      setDraft('')
      return
    }
    if (isSubmitting || !focus || !library) return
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
      const answer = await runAiTaskChatReply({
        aiPreferences,
        library,
        taskId: focus.taskId,
        node: focus.node,
        prompt,
        previousMessages,
        signal: controller.signal,
        onMessageDelta: (delta) => setStreamingMessage((current) => current + delta),
        onThinkingDelta: (delta) => setStreamingThinking((current) => current + delta),
        prompts: prompts.handlers,
      })
      setMessages((current) => [...current, { role: 'assistant', content: answer }])
    } catch (submitError) {
      setError(controller.signal.aborted ? 'Consulta cancelada.' : describeAiFeedbackError(submitError, 'No se pudo consultar la tarea.'))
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

  const disabled = !focus || (isSubmitting && !awaitingClarification)

  return (
    <>
      <header className="notia-meeting-chat-header">
        <div>
          <strong>{focus ? focus.taskTitle : 'Chat de la tarea'}</strong>
          <span>{focus ? `Sobre: ${focus.nodeLabel}` : 'Abrí una tarea en Tareas IA.'}</span>
        </div>
        <span className="notia-meeting-chat-ephemeral">Efímero · no se guarda</span>
        <NotiaButton type="button" variant="ghost" size="icon" onClick={onClose} aria-label="Cerrar el chat">
          <X size={16} />
        </NotiaButton>
      </header>

      {messages.length === 0 && !isSubmitting ? (
        <section className="notia-chat-thread" aria-live="polite">
          <div className="notia-chat-empty">
            <Workflow size={18} />
            <strong>{focus ? 'Preguntá o corregí la tarea' : 'Elegí una tarea'}</strong>
            <p>{focus
              ? 'Podés preguntar qué hizo, darle una indicación al agente que trabaja, cambiar el pedido de un paso o el objetivo entero, y pausarla o reanudarla.'
              : 'Abrí una tarea en Tareas IA y tocá un paso o un nodo del flujo para hablar de esa parte.'}</p>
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
          <span>{focus ? focus.nodeLabel : 'Sin tarea abierta'}</span>
        </div>
        <div className="notia-chat-composer-field">
          <textarea
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={handleKeyDown}
            disabled={disabled}
            placeholder={awaitingClarification ? 'Respondé al asistente…' : 'Ej.: «en este paso usá la planilla de 2026»'}
            aria-label="Mensaje sobre la tarea"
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
            <NotiaButton type="submit" variant="primary" size="icon" disabled={disabled || !draft.trim()} aria-label={awaitingClarification ? 'Enviar respuesta' : 'Enviar mensaje'}>
              <Send size={18} />
            </NotiaButton>
          </div>
        </div>
      </form>
    </>
  )
}
