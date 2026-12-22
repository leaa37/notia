import './installWikiTransport'
import { useCallback, useEffect, useMemo, useRef, useState, type MutableRefObject } from 'react'
import { Provider, shallowEqual } from 'react-redux'
import { MainView } from '../../../components/notia/MainView'
import { AppDialogModal } from '../../../components/notia/AppDialogModal'
import { MARKDOWN_AUTOSAVE_DEBOUNCE_MS } from '../../../components/notia/hooks/useTextDocumentAutosave'
import { ConfirmationEngineProvider } from '../../../context/confirmation/ConfirmationEngine'
import { selectDialogState } from '../../../features/documents/documentsSelectors'
import { setDialogState } from '../../../features/documents/documentsSlice'
import { normalizeLibraryContexts } from '../../../services/contexts/libraryContexts'
import { flushPendingEditorChanges } from '../../../services/markdown/pendingEditorChanges'
import { store } from '../../../store/index'
import { useAppDispatch, useAppSelector } from '../../../store/hooks'
import type { NotiaLibrary } from '../../../types/notia'
import type { NotiaDocumentSaveStatus, OpenTextFileDocument } from '../../../types/views/fileDocument'
import { PublicSpaceError, readOwnerDocument, saveOwnerDocument } from '../services/publicSpaceClient'
import '../../../styles/notia.css'

/** What the page around the editor asks of it. */
export interface OwnerEditorController {
  /** Saves what the editor holds now; rejects when it cannot be saved. */
  flush: () => Promise<void>
}

export interface OwnerPageEditorProps {
  /** The note of the page. */
  path: string
  title: string
  theme: 'light' | 'dark'
  /** Changes when the page changed outside the editor (published, linked): it opens again. */
  reloadKey: number
  controllerRef: MutableRefObject<OwnerEditorController | null>
  onSaved: () => void
  /** Whether the page has changes readers do not see until Merge: as the
   * server says when it opens and saves, and as soon as a published page is
   * typed into. */
  onPendingChange: (pending: boolean) => void
  onError: (message: string) => void
}

interface Loaded {
  path: string
  source: string
}

const CONFLICT_MESSAGE = 'La página cambió en otro lado (en Notia o en otra pestaña). Recargá la página para seguir editando.'
const NO_LINK_TARGETS: never[] = []
const ignoreSelection = () => undefined
// Links of the page open from the site's index, not from the editor.
const ignoreLink = () => undefined
// The wiki keeps the public context: the editor shows it locked.
const PUBLIC_CONTEXT = '#Publico'

function EditorSurface({ path, title, theme, reloadKey, controllerRef, onSaved, onPendingChange, onError }: OwnerPageEditorProps) {
  const dispatch = useAppDispatch()
  const dialogState = useAppSelector(selectDialogState, shallowEqual)
  const [loaded, setLoaded] = useState<Loaded | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [status, setStatus] = useState<NotiaDocumentSaveStatus>('idle')
  const sourceRef = useRef('')
  const savedRef = useRef({ source: '', revision: '' })
  const timerRef = useRef<number | undefined>(undefined)
  const savingRef = useRef<Promise<void> | null>(null)
  // A published page or one with pending changes saves apart from readers.
  const keepsApartRef = useRef(false)
  const callbacksRef = useRef({ onSaved, onPendingChange, onError })
  useEffect(() => {
    callbacksRef.current = { onSaved, onPendingChange, onError }
  }, [onSaved, onPendingChange, onError])
  const contexts = useMemo(() => normalizeLibraryContexts(undefined), [])
  const library = useMemo<NotiaLibrary>(() => ({ id: 'wiki', name: 'Wiki', path: '' }), [])

  useEffect(() => {
    const controller = new AbortController()
    setLoaded(null)
    setLoadError(null)
    readOwnerDocument(path, controller.signal)
      .then((document) => {
        sourceRef.current = document.content
        savedRef.current = { source: document.content, revision: document.revision }
        keepsApartRef.current = document.pending || document.published
        callbacksRef.current.onPendingChange(document.pending)
        setStatus('idle')
        setLoaded({ path, source: document.content })
      })
      .catch((error: unknown) => {
        if (!controller.signal.aborted) setLoadError(error instanceof Error ? error.message : 'No se pudo abrir la página.')
      })
    return () => controller.abort()
  }, [path, reloadKey])

  /** Saves what the editor shows, once at a time; a change meanwhile saves again. */
  const save = useCallback(async (): Promise<void> => {
    while (savingRef.current) await savingRef.current.catch(() => undefined)
    const source = sourceRef.current
    if (source === savedRef.current.source) return
    setStatus('saving')
    const run = saveOwnerDocument(path, source, savedRef.current.revision)
      .then((saved) => {
        savedRef.current = { source, revision: saved.revision }
        keepsApartRef.current = keepsApartRef.current || saved.pending
        setStatus(sourceRef.current === source ? 'idle' : 'saving')
        if (sourceRef.current === source) callbacksRef.current.onPendingChange(saved.pending)
        callbacksRef.current.onSaved()
      })
      .catch((error: unknown) => {
        setStatus('error')
        const message = error instanceof PublicSpaceError && error.status === 409
          ? CONFLICT_MESSAGE
          : error instanceof Error ? error.message : 'No se pudo guardar la página.'
        callbacksRef.current.onError(message)
        throw error
      })
      .finally(() => {
        savingRef.current = null
      })
    savingRef.current = run
    await run
  }, [path])

  const flush = useCallback(async () => {
    flushPendingEditorChanges()
    window.clearTimeout(timerRef.current)
    await save()
  }, [save])

  useEffect(() => {
    controllerRef.current = { flush }
    return () => {
      controllerRef.current = null
    }
  }, [controllerRef, flush])

  // Leaving the page or the editor saves what is pending.
  useEffect(() => {
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      flushPendingEditorChanges()
      if (sourceRef.current === savedRef.current.source) return
      void save().catch(() => undefined)
      event.preventDefault()
    }
    window.addEventListener('beforeunload', onBeforeUnload)
    return () => {
      window.removeEventListener('beforeunload', onBeforeUnload)
      flushPendingEditorChanges()
      window.clearTimeout(timerRef.current)
      void save().catch(() => undefined)
    }
  }, [save])

  const change = useCallback((source: string) => {
    sourceRef.current = source
    if (keepsApartRef.current && source !== savedRef.current.source) callbacksRef.current.onPendingChange(true)
    window.clearTimeout(timerRef.current)
    timerRef.current = window.setTimeout(() => void save().catch(() => undefined), MARKDOWN_AUTOSAVE_DEBOUNCE_MS)
  }, [save])

  const document = useMemo<OpenTextFileDocument | null>(() => (loaded
    ? { path: loaded.path, name: title, extension: 'md', viewKind: 'markdown', source: loaded.source, lockedContext: PUBLIC_CONTEXT }
    : null), [loaded, title])

  return (
    <div className={`notia-app-shell notia-theme-${theme} ps-owner-editor`}>
      {loadError ? (
        <div className="ps-state" role="alert"><p>{loadError}</p></div>
      ) : document ? (
        <MainView
          key={`${document.path}-${reloadKey}`}
          activeDocument={document}
          saveStatus={status}
          onTextDocumentChange={change}
          markdownWikiLinkTargets={NO_LINK_TARGETS}
          onOpenLinkedFile={ignoreLink}
          onSelectionChange={ignoreSelection}
          externalSourceUpdate={null}
          theme={theme}
          contexts={contexts}
          activeLibrary={library}
        />
      ) : (
        <div className="ps-loading" role="status" aria-label="Abriendo el editor"><span /><span /><span /></div>
      )}
      <AppDialogModal
        open={Boolean(dialogState)}
        title={dialogState?.title ?? ''}
        message={dialogState?.message ?? ''}
        confirmLabel="Aceptar"
        onConfirm={() => dispatch(setDialogState(null))}
        onClose={() => dispatch(setDialogState(null))}
      />
    </div>
  )
}

/** The app's note editor over a page of the wiki, saving to the site's server. */
export default function OwnerPageEditor(props: OwnerPageEditorProps) {
  return (
    <Provider store={store}>
      <ConfirmationEngineProvider>
        <EditorSurface {...props} />
      </ConfirmationEngineProvider>
    </Provider>
  )
}
