import './installWikiTransport'
import { useCallback, useEffect, useRef, useState } from 'react'
import { Provider } from 'react-redux'
import { AppDialogModal } from '../../../components/notia/AppDialogModal'
import { ChatComposer } from '../../../components/notia/views/chat/ChatComposer'
import { ChatPanelHeader } from '../../../components/notia/views/chat/ChatPanelHeader'
import { ChatPanelWelcome } from '../../../components/notia/views/chat/ChatPanelWelcome'
import { ChatThread } from '../../../components/notia/views/chat/ChatThread'
import type { ChatStarter } from '../../../components/notia/views/chat/ChatWorkspaceViewTypes'
import { useAgentTurnPrompts } from '../../../components/notia/views/chat/useAgentTurnPrompts'
import { ConfirmationEngineProvider } from '../../../context/confirmation/ConfirmationEngine'
import { describeAiFeedbackError } from '../../../services/ai/aiFeedbackRuntime'
import { startChatTurn, type ChatTurnHandle } from '../../../services/chat/aiChatRuntime'
import type { StoredChatMessage } from '../../../services/chat/chatDocumentStorage'
import { store } from '../../../store/index'
import type { NotiaLibrary } from '../../../types/notia'
import { clearWikiChat, readWikiChat } from '../services/publicSpaceClient'
import '../../../styles/notia.css'

/*
 * The Owner's AI chat of the wiki, in the site's right panel, with the parts
 * of the app's side chat: header, thread (with the agent's questions,
 * confirmations and the changes it asks to apply) and composer. One chat
 * for the whole wiki: the server keeps it and runs each turn in Rust with
 * the wiki's tools only. The page only says which page is open.
 */

export interface WikiAssistantChatProps {
  theme: 'light' | 'dark'
  /** The note of the page the Owner has open, if any. */
  openPage: string | null
  /** The page's title, for the context chip. */
  openPageTitle: string | null
  /** Saves the editor before a turn, so the assistant reads what the Owner wrote. */
  onBeforeTurn: () => Promise<void>
  /** The assistant changed pages: the site and the editor read them again. */
  onDataChanged: () => void
  onClose: () => void
}

const MODEL_LABEL = 'IA de Notia'
const NO_PATHS: string[] = []
const LIBRARY: NotiaLibrary = { id: 'wiki', name: 'Wiki', path: '' }

const WIKI_HINT = 'Un asistente de escritura para toda la wiki: lee, busca, sugiere y cambia sus páginas. La página abierta se suma como contexto.'

const WIKI_STARTERS: ChatStarter[] = [
  { title: 'Revisá esta página', description: 'Ortografía, claridad y tono de la página abierta.', prompt: 'Revisá la página abierta: ortografía, claridad y tono. Proponé los cambios antes de aplicarlos.' },
  { title: 'Mejorá la estructura', description: 'Cómo ordenar las páginas y las secciones de la wiki.', prompt: 'Leé la wiki y sugerí cómo mejorar su estructura: el orden de las páginas, las secciones y lo que falta.' },
  { title: 'Qué falta en la wiki', description: 'Temas que convendría sumar como páginas nuevas.', prompt: '¿Qué temas faltan en la wiki? Sugerí páginas nuevas con un esquema de cada una.' },
  { title: 'Resumí esta página', description: 'Una síntesis corta de la página abierta.', prompt: 'Resumí la página abierta en pocas líneas.' },
]

function ChatPanel({ theme, openPage, openPageTitle, onBeforeTurn, onDataChanged, onClose }: WikiAssistantChatProps) {
  const [messages, setMessages] = useState<StoredChatMessage[]>([])
  const [isLoading, setIsLoading] = useState(true)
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

  useEffect(() => {
    const controller = new AbortController()
    readWikiChat(controller.signal)
      .then((history) => setMessages(history.messages))
      .catch((loadError: unknown) => {
        if (!controller.signal.aborted) setError(loadError instanceof Error ? loadError.message : 'No se pudo abrir el chat de la wiki.')
      })
      .finally(() => {
        if (!controller.signal.aborted) setIsLoading(false)
      })
    return () => controller.abort()
  }, [])

  useEffect(() => () => turnRef.current?.abort(), [])

  const clearStreaming = () => {
    setStreamingThinking('')
    setStreamingAssistantMessage('')
  }
  const prompts = useAgentTurnPrompts(clearStreaming)

  const send = async (text: string) => {
    const message = text.trim()
    if (!message || isSubmitting || isLoading) return
    const previous = messages
    const previousDraft = draft
    let turnMessages: StoredChatMessage[] = [...previous, { role: 'user', content: message }]
    setMessages(turnMessages)
    setDraft('')
    setError(null)
    setIsSubmitting(true)
    clearStreaming()
    let turn: ChatTurnHandle | null = null
    try {
      await onBeforeTurn()
      turn = startChatTurn({
        libraryId: LIBRARY.id,
        mode: 'wiki',
        message,
        // The server keeps the conversation; the turn names the open page.
        context: openPage,
        chat: { kind: 'transient', messages: [] },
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
      const outcome = await turn.promise
      if (outcome.answer.trim()) setMessages([...turnMessages, { role: 'assistant', content: outcome.answer }])
      if (outcome.dataChanged) onDataChanged()
      if (outcome.error) setError(outcome.error.message)
    } catch (turnError) {
      // As in the app: the conversation and the draft go back to before the
      // message (the server saved nothing), and the error shows in a dialog.
      setMessages(previous)
      setDraft(previousDraft)
      if (!(turnError instanceof DOMException && turnError.name === 'AbortError')) {
        setError(describeAiFeedbackError(turnError, 'No se pudo completar la consulta con la IA.'))
      }
    } finally {
      if (turn && turnRef.current === turn) turnRef.current = null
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
    clearWikiChat()
      .then(() => {
        setMessages([])
        setDraft('')
        setError(null)
      })
      .catch((clearError: unknown) => setError(clearError instanceof Error ? clearError.message : 'No se pudo empezar un chat nuevo.'))
  }, [])

  const { awaitingClarification } = prompts
  const lastAssistantMessage = [...messages].reverse().find((entry) => entry.role === 'assistant')?.content ?? null
  const isWelcome = messages.length === 0 && !isSubmitting && !isLoading

  return (
    <div className={`notia-app-shell notia-theme-${theme} ps-wiki-chat-shell`}>
      <div className="notia-right-panel notia-right-panel--open ps-wiki-chat-panel">
        <main className="notia-main notia-chat-view notia-published-chat" data-notia-prevent-menu-close>
          <section className="notia-chat-shell">
            <div className="notia-chat-layout">
              <section className="notia-chat-main">
                <ChatPanelHeader
                  agents={[]}
                  selectedAgentFileName=""
                  isAgentChangeDisabled
                  onSelectAgent={() => undefined}
                  chatTitle="Chat de la wiki"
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
                    starters={WIKI_STARTERS}
                  hint={WIKI_HINT}
                    isDisabled={isSubmitting}
                    onSendStarter={(prompt) => void send(prompt)}
                  />
                ) : (
                  <ChatThread
                    messages={messages}
                    isSubmitting={isSubmitting}
                    isChatLoading={isLoading}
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
                  canSubmit={draft.trim().length > 0 && !isLoading && (!isSubmitting || awaitingClarification)}
                  isSubmitting={isSubmitting && !awaitingClarification}
                  awaitingAgentClarification={awaitingClarification}
                  isAiAvailable
                  library={LIBRARY}
                  canAttach={false}
                  canDictate={false}
                  composerContext={{ label: openPageTitle ? `Wiki · ${openPageTitle}` : 'Wiki', kind: 'view' }}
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
      </div>
    </div>
  )
}

export default function WikiAssistantChat(props: WikiAssistantChatProps) {
  return (
    <Provider store={store}>
      <ConfirmationEngineProvider>
        <ChatPanel {...props} />
      </ConfirmationEngineProvider>
    </Provider>
  )
}
