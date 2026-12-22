import { useEffect, useRef, useState, useSyncExternalStore, type FormEvent, type KeyboardEvent } from 'react'
import { Bot, Send, X } from 'lucide-react'
import { NotiaButton } from '../../../common/NotiaButton'
import type { StoredChatMessage } from '../../../../services/chat/chatDocumentStorage'
import { runMeetingEphemeralChatReply } from '../../../../services/chat/meetingEphemeralChatRuntime'
import {
  getMeetingTranscriptContext,
  subscribeMeetingTranscriptContext,
} from '../../../../services/meeting/meetingTranscriptContext'
import { getMeetingContext } from '../../../../services/meeting/meetingService'
import type { AiPreferences } from '../../../../services/preferences/aiSettingsStorage'
import type { NotiaLibrary } from '../../../../types/notia'
import { ChatThread } from './ChatThread'
import { useAgentTurnPrompts } from './useAgentTurnPrompts'
import { describeAiFeedbackError } from '../../../../services/ai/aiFeedbackRuntime'

interface MeetingEphemeralChatProps {
  aiPreferences: AiPreferences
  library: NotiaLibrary | null
  onLibraryChanged: () => void
}

export function MeetingEphemeralChat({ aiPreferences, library, onLibraryChanged }: MeetingEphemeralChatProps) {
  const meeting = useSyncExternalStore(
    subscribeMeetingTranscriptContext,
    getMeetingTranscriptContext,
    getMeetingTranscriptContext,
  )
  const hasTranscript = meeting.available && meeting.meetingId !== null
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

  useEffect(() => {
    return () => {
      // La sesión continúa en el runtime nativo aunque el WebView pase a
      // segundo plano; solo se cancela al desmontar el componente.
      abortControllerRef.current?.abort()
    }
  }, [])
  useEffect(() => {
    const thread = threadRef.current
    if (thread) thread.scrollTop = thread.scrollHeight
  }, [messages, streamingMessage, streamingThinking, prompts.threadProps.pendingAgentConfirmation, prompts.threadProps.pendingAgentQuestion])

  const submitQuestion = async () => {
    const question = draft.trim()
    if (!question) return
    // While the agent waits for an answer, the composer answers it.
    if (prompts.answerClarification(question)) {
      setDraft('')
      return
    }
    if (isSubmitting) return
    const noTranscript = 'Todavía no hay una transcripción de Meeting para consultar.'
    if (!hasTranscript || !meeting.meetingId) {
      setError(noTranscript)
      return
    }
    if (!library) {
      setError('Abrí una biblioteca para usar el chat de Meeting.')
      return
    }
    // The transcript as it is now, including the lines of a recording in progress.
    setIsSubmitting(true)
    let transcript: string
    try {
      transcript = await getMeetingContext(meeting.meetingId)
    } catch (contextError) {
      setError(contextError instanceof Error ? contextError.message : noTranscript)
      setIsSubmitting(false)
      return
    }
    if (!transcript.trim()) {
      setError(noTranscript)
      setIsSubmitting(false)
      return
    }

    const previousMessages = messages
    const userMessage: StoredChatMessage = { role: 'user', content: question }
    const controller = new AbortController()
    abortControllerRef.current = controller
    setMessages((current) => [...current, userMessage])
    setDraft('')
    setStreamingMessage('')
    setStreamingThinking('')
    setError(null)
    setIsSubmitting(true)

    try {
      const answer = await runMeetingEphemeralChatReply({
        aiPreferences,
        library,
        transcript,
        prompt: question,
        previousMessages,
        signal: controller.signal,
        onMessageDelta: (delta) => setStreamingMessage((current) => current + delta),
        onThinkingDelta: (delta) => setStreamingThinking((current) => current + delta),
        prompts: prompts.handlers,
      })
      setMessages((current) => [...current, { role: 'assistant', content: answer }])
      onLibraryChanged()
    } catch (submitError) {
      setError(controller.signal.aborted
        ? 'Consulta cancelada.'
        : describeAiFeedbackError(submitError, 'No se pudo consultar la transcripción.'))
    } finally {
      if (abortControllerRef.current === controller) abortControllerRef.current = null
      setStreamingMessage('')
      setStreamingThinking('')
      setIsSubmitting(false)
    }
  }

  const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    void submitQuestion()
  }

  const handleKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault()
      void submitQuestion()
    }
  }

  const cancelReply = () => abortControllerRef.current?.abort()

  return (
    <main className="notia-main notia-chat-view">
      <section className="notia-chat-shell">
        <div className="notia-chat-layout">
          <section className="notia-chat-main">
            <header className="notia-meeting-chat-header">
              <div>
                <strong>Chat de Meeting</strong>
                <span>Usa la transcripción actual como contexto.</span>
              </div>
              <span className="notia-meeting-chat-ephemeral">Efímero · no se guarda</span>
            </header>

            {messages.length === 0 && !isSubmitting ? (
              <section className="notia-chat-thread" aria-live="polite">
                <div className="notia-chat-empty">
                  <Bot size={18} />
                  <strong>{hasTranscript ? 'Preguntá sobre la reunión' : 'Esperando una transcripción'}</strong>
                  <p>{hasTranscript
                    ? 'Podés pedir un resumen, acuerdos, tareas o detalles mencionados durante el Meeting.'
                    : 'Iniciá una grabación o escribí una transcripción para habilitar este chat.'}</p>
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
                <span>{hasTranscript ? 'Transcripción de Meeting disponible' : 'Sin transcripción disponible'}</span>
              </div>
              <div className="notia-chat-composer-field">
                <textarea
                  value={draft}
                  onChange={(event) => setDraft(event.target.value)}
                  onKeyDown={handleKeyDown}
                  disabled={(isSubmitting && !awaitingClarification) || !hasTranscript}
                  placeholder={awaitingClarification ? 'Respondé al asistente…' : 'Preguntá algo sobre la transcripción…'}
                  aria-label="Pregunta sobre la transcripción de Meeting"
                />
              </div>
              <div className="notia-chat-composer-footer">
                <span>Enter para enviar · Shift+Enter para nueva línea</span>
                <div className="notia-chat-composer-actions">
                  {isSubmitting ? (
                    <NotiaButton type="button" variant="ghost" size="icon" onClick={cancelReply} aria-label="Cancelar respuesta">
                      <X size={18} />
                    </NotiaButton>
                  ) : null}
                  <NotiaButton type="submit" variant="primary" size="icon" disabled={(isSubmitting && !awaitingClarification) || !draft.trim() || !hasTranscript} aria-label={awaitingClarification ? 'Enviar respuesta' : 'Enviar pregunta'}>
                    <Send size={18} />
                  </NotiaButton>
                </div>
              </div>
            </form>
          </section>
        </div>
      </section>
    </main>
  )
}
