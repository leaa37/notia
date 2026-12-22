import { useEffect, useRef, type FormEvent } from 'react'
import { ArrowRight, X } from 'lucide-react'
import { ChatThread } from '../chat/ChatThread'
import { formatClock } from './meetingDisplay'
import { useMeetingAsk, type MeetingAsk, type MeetingAskInput } from './useMeetingAsk'
import type { MeetingQuestion } from '../../../../services/meeting/meetingTypes'

interface MeetingAskConversationProps {
  conversation: MeetingAsk
  /** Questions asked in the meeting, with their minute. */
  suggestions: MeetingQuestion[]
}

/** The meeting's own questions to start with, then the answers. */
export function MeetingAskConversation({ conversation, suggestions }: MeetingAskConversationProps) {
  const { messages, streaming, isAsking, promptProps, error, ask } = conversation
  const threadRef = useRef<HTMLDivElement | null>(null)
  useEffect(() => {
    const thread = threadRef.current
    if (thread) thread.scrollTop = thread.scrollHeight
  }, [messages, streaming, promptProps.pendingAgentConfirmation, promptProps.pendingAgentQuestion])

  return (
    <>
      {suggestions.length > 0 && messages.length === 0 ? (
        <ul className="notia-meeting-suggestions" aria-label="Preguntas de la reunión">
          {suggestions.map((suggestion) => (
            <li key={suggestion.question}>
              <button
                type="button"
                className="notia-meeting-suggestion"
                disabled={isAsking}
                onClick={() => void ask(suggestion.question)}
              >
                <time>{formatClock(suggestion.atMs)}</time>
                <span>{suggestion.question}</span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      {messages.length > 0 || isAsking ? (
        <div className="notia-meeting-ask-thread">
          <ChatThread
            messages={messages}
            isSubmitting={isAsking}
            isChatLoading={false}
            isCheckingAiHealth={false}
            aiAvailabilityMessage={null}
            selectedChatFilePath={null}
            showHistoryPanel={false}
            streamingThinking=""
            streamingAssistantMessage={streaming}
            {...promptProps}
            threadRef={threadRef}
          />
        </div>
      ) : null}
      {error ? <p className="notia-meeting-error-text" role="alert">{error}</p> : null}
    </>
  )
}

/** Where the person writes a question, or cancels the one being answered. */
export function MeetingAskForm({ conversation }: { conversation: MeetingAsk }) {
  const { draft, setDraft, isAsking, awaitingClarification, ask, cancel } = conversation
  const busy = isAsking && !awaitingClarification
  const handleSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    void ask(draft)
  }
  return (
    <form className="notia-meeting-ask-form" onSubmit={handleSubmit}>
      <input
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        placeholder={awaitingClarification ? 'Respondé al asistente…' : 'Escribí una pregunta…'}
        aria-label={awaitingClarification ? 'Responder al asistente' : 'Preguntar sobre la reunión'}
        disabled={busy}
      />
      {busy ? (
        <button type="button" className="notia-meeting-icon-button" aria-label="Cancelar consulta" onClick={cancel}>
          <X size={15} aria-hidden="true" />
        </button>
      ) : (
        <button type="submit" className="notia-meeting-icon-button notia-meeting-send" aria-label="Enviar pregunta" disabled={!draft.trim()}>
          <ArrowRight size={15} aria-hidden="true" />
        </button>
      )}
    </form>
  )
}

interface MeetingAskPanelProps extends MeetingAskInput {
  /** Questions asked in the meeting, with their minute. */
  suggestions: MeetingQuestion[]
}

/** Questions about the finished meeting; the conversation is not saved. */
export function MeetingAskPanel({ transcript, suggestions, aiPreferences, library }: MeetingAskPanelProps) {
  const conversation = useMeetingAsk({ transcript, aiPreferences, library })
  return (
    <section className="notia-meeting-card notia-meeting-ask" aria-labelledby="meeting-ask-title">
      <h2 id="meeting-ask-title">Preguntale a la reunión</h2>
      <p>Respuestas con el minuto exacto donde se dijo.</p>
      <MeetingAskConversation conversation={conversation} suggestions={suggestions} />
      <MeetingAskForm conversation={conversation} />
    </section>
  )
}
