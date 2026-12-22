import { useCallback, useEffect, useRef, useState } from 'react'
import { AppDialogModal } from '../../../components/notia/AppDialogModal'
import { ChatComposer } from '../../../components/notia/views/chat/ChatComposer'
import { ChatPanelHeader } from '../../../components/notia/views/chat/ChatPanelHeader'
import { ChatPanelWelcome } from '../../../components/notia/views/chat/ChatPanelWelcome'
import { ChatThread } from '../../../components/notia/views/chat/ChatThread'
import { DEFAULT_CHAT_STARTERS } from '../../../components/notia/views/chat/chatStarters'
import { buildRightPanelChatContextChip } from '../../../components/notia/hooks/useRightPanelChatContext'
import { startChatTurn, type ChatTurnHandle } from '../../../services/chat/aiChatRuntime'
import { describeAiFeedbackError } from '../../../services/ai/aiFeedbackRuntime'
import type { StoredChatMessage } from '../../../services/chat/chatDocumentStorage'
import { useAgentTurnPrompts } from '../../../components/notia/views/chat/useAgentTurnPrompts'
import type { NotiaLibrary } from '../../../types/notia'

/*
 * The chat of a published Task Manager, with the parts of the app's side
 * chat: its header (without agents or history: the chat is ephemeral), its
 * thread with the agent's questions, confirmations and plans, and its
 * composer. Turns run with the app's chat client; the publication server
 * runs them in Rust as the session's user, over the published boards only.
 * The conversation lives in this page and is lost when it closes.
 */

interface PublishedTaskManagerChatProps {
  library: NotiaLibrary
  /** Board or view open in the Task Manager, for the context chip. */
  panelId: string
  onClose: () => void
}

const MODEL_LABEL = 'IA de Notia'
const NO_PATHS: string[] = []

export function PublishedTaskManagerChat({ library, panelId, onClose }: PublishedTaskManagerChatProps) {
  const [messages, setMessages] = useState<StoredChatMessage[]>([])
  const [draft, setDraft] = useState('')
  const [isSubmitting, setIsSubmitting] = useState(false)
  const [streamingThinking, setStreamingThinking] = useState('')
  const [streamingAssistantMessage, setStreamingAssistantMessage] = useState('')
  const [error, setError] = useState<string | null>(null)
  const turnRef = useRef<ChatTurnHandle | null>(null)
  const threadRef = useRef<HTMLDivElement | null>(null)
  const triggerRef = useRef<HTMLButtonElement | null>(null)
  const panelRef = useRef<HTMLDivElement | null>(null)
  const imageInputRef = useRef<HTMLInputElement | null>(null)

  useEffect(() => () => turnRef.current?.abort(), [])

  const clearStreaming = () => {
    setStreamingThinking('')
    setStreamingAssistantMessage('')
  }
  const prompts = useAgentTurnPrompts(clearStreaming)

  const send = async (text: string) => {
    const message = text.trim()
    if (!message || isSubmitting) return
    const previous = messages
    const previousDraft = draft
    let turnMessages: StoredChatMessage[] = [...previous, { role: 'user', content: message }]
    setMessages(turnMessages)
    setDraft('')
    setError(null)
    setIsSubmitting(true)
    clearStreaming()
    const turn = startChatTurn({
      libraryId: library.id,
      mode: 'published',
      message,
      chat: { kind: 'transient', messages: previous },
    }, {
      onAgentMessage: (agentMessage) => {
        turnMessages = [...turnMessages, agentMessage]
        setMessages(turnMessages)
        clearStreaming()
      },
      onAssistantNote: (note) => {
        turnMessages = [...turnMessages, { role: 'assistant', content: note }]
        setMessages(turnMessages)
        clearStreaming()
      },
      onThinkingDelta: (delta) => setStreamingThinking((current) => current + delta),
      onMessageDelta: (delta) => setStreamingAssistantMessage((current) => current + delta),
      ...prompts.handlers,
    })
    turnRef.current = turn
    try {
      const outcome = await turn.promise
      if (outcome.answer.trim()) setMessages([...turnMessages, { role: 'assistant', content: outcome.answer }])
      if (outcome.error) setError(outcome.error.message)
    } catch (turnError) {
      // As in the app: the conversation and the draft go back to before the
      // message, and the error shows in a dialog.
      setMessages(previous)
      setDraft(previousDraft)
      if (!(turnError instanceof DOMException && turnError.name === 'AbortError')) {
        setError(describeAiFeedbackError(turnError, 'No se pudo completar la consulta con la IA.'))
      }
    } finally {
      if (turnRef.current === turn) turnRef.current = null
      setIsSubmitting(false)
      clearStreaming()
    }
  }

  const submitText = (text: string) => {
    // While the agent waits for an answer, the composer answers it.
    if (prompts.answerClarification(text)) {
      setDraft('')
      return
    }
    void send(text)
  }

  const startNewChat = useCallback(() => {
    turnRef.current?.abort()
    setMessages([])
    setDraft('')
    setError(null)
  }, [])

  const { awaitingClarification } = prompts
  const lastAssistantMessage = [...messages].reverse().find((message) => message.role === 'assistant')?.content ?? null
  const isWelcome = messages.length === 0 && !isSubmitting

  return (
    <main className="notia-main notia-chat-view notia-published-chat" data-notia-prevent-menu-close>
      <section className="notia-chat-shell">
        <div className="notia-chat-layout">
          <section className="notia-chat-main">
            <ChatPanelHeader
              agents={[]}
              selectedAgentFileName=""
              isAgentChangeDisabled
              onSelectAgent={() => undefined}
              chatTitle={null}
              library={null}
              selectedChatFilePath={null}
              agentLookOf={() => ({ name: 'Notia', initials: 'N', colorIndex: 0 })}
              onPickChat={() => undefined}
              onNewChat={startNewChat}
              onDeleteChat={() => Promise.resolve()}
              onClose={onClose}
              showHistory={false}
            />
            {isWelcome ? (
              <ChatPanelWelcome
                agent={null}
                starters={DEFAULT_CHAT_STARTERS}
                isDisabled={isSubmitting}
                onSendStarter={(prompt) => void send(prompt)}
              />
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
                streamingAssistantMessage={streamingAssistantMessage}
                {...prompts.threadProps}
                threadRef={threadRef}
              />
            )}
            <ChatComposer
              variant="panel"
              draft={draft}
              setDraft={setDraft}
              canSubmit={draft.trim().length > 0 && (!isSubmitting || awaitingClarification)}
              isSubmitting={isSubmitting && !awaitingClarification}
              awaitingAgentClarification={awaitingClarification}
              isAiAvailable
              library={library}
              canAttach={false}
              canDictate={false}
              composerContext={buildRightPanelChatContextChip('task-manager', null, panelId, null)}
              activeModelLabel={MODEL_LABEL}
              selectedImageAttachments={[]}
              selectedLibraryFileSummary={[]}
              selectedLibraryFilePaths={NO_PATHS}
              effectiveSelectedContextPaths={NO_PATHS}
              effectiveSelectedContextMode="index"
              transientContextSummaryLabel={null}
              transientContextDisplayPaths={NO_PATHS}
              hasTransientContext={false}
              isAttachmentMenuOpen={false}
              attachmentMenuPosition={null}
              onRemoveImage={() => undefined}
              onRemoveFile={() => undefined}
              onToggleAttachmentMenu={() => undefined}
              onSelectImage={() => undefined}
              onOpenLibraryFilesModal={() => undefined}
              onSubmit={() => submitText(draft)}
              onSubmitText={submitText}
              lastAssistantMessage={lastAssistantMessage}
              onCancel={() => turnRef.current?.abort()}
              triggerRef={triggerRef}
              panelRef={panelRef}
              imageInputRef={imageInputRef}
            />
            <p className="notia-chat-panel-hint">Enter para enviar · Shift + Enter para salto de línea</p>
          </section>
          <AppDialogModal
            open={Boolean(error)}
            title="No se pudo completar la accion"
            message={error ?? ''}
            onConfirm={() => setError(null)}
            onClose={() => setError(null)}
          />
        </div>
      </section>
    </main>
  )
}
