import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react'
import type { OwnerEditorController } from '../editor/OwnerPageEditor'
import {
  createOwnerEntry,
  deleteOwnerFolder,
  deleteOwnerPage,
  discardOwnerChanges,
  METRICS_PATH,
  mergeOwnerChanges,
  moveOwnerFolder,
  moveOwnerPage,
  PublicSpaceError,
  readOwnerSession,
  readPage,
  readSpace,
  recordVisit,
  renameOwnerPage,
  setOwnerPagePublished,
  signInOwner,
  signOutOwner,
  type FolderMove,
  type OwnerEntryKind,
  type OwnerSession,
  type PageMove,
  type PublicPage,
  type PublicSpace,
} from '../services/publicSpaceClient'
import type { IndexDeletion, IndexPage } from './IndexContextMenu'
import { MetricsPage } from './MetricsPage'
import { ConfirmDialog, LoginDialog, NameDialog } from './OwnerDialogs'
import { PageArticle } from './PageArticle'
import { PageOutline } from './PageOutline'
import { SearchDialog } from './SearchDialog'
import { SpaceSidebar, type IndexEditing } from './SpaceSidebar'

// The app's editor and the AI chat load only for the signed-in Owner.
const OwnerPageEditor = lazy(() => import('../editor/OwnerPageEditor'))
const WikiAssistantChat = lazy(() => import('../editor/WikiAssistantChat'))

type Theme = 'light' | 'dark'
const THEME_KEY = 'notia-public-space-theme'
/** After a save, the index reads the titles again once typing pauses. */
const INDEX_REFRESH_DELAY_MS = 1500

function initialTheme(): Theme {
  try {
    const stored = window.localStorage.getItem(THEME_KEY)
    if (stored === 'light' || stored === 'dark') return stored
  } catch {
    // Storage blocked: follow the system.
  }
  return window.matchMedia?.('(prefers-color-scheme: light)').matches ? 'light' : 'dark'
}

function jumpTo(id: string): void {
  const target = document.getElementById(decodeURIComponent(id))
  target?.scrollIntoView({ behavior: 'smooth', block: 'start' })
}

/** Whether a click on a link should stay in the site. */
function internalTarget(event: React.MouseEvent): HTMLAnchorElement | null {
  if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return null
  const anchor = (event.target as HTMLElement).closest('a')
  const href = anchor?.getAttribute('href')
  if (!anchor || !href || anchor.target === '_blank' || anchor.hasAttribute('download')) return null
  return href.startsWith('/') && !href.startsWith('/files/') ? anchor : null
}

interface Loaded {
  path: string
  page: PublicPage | null
  error: string | null
}

/** A dialog the Owner has open. */
type OwnerDialog =
  | { kind: 'login' }
  | { kind: 'create'; entry: OwnerEntryKind; folder: string; after?: string }
  | { kind: 'delete'; target: IndexDeletion }
  | { kind: 'rename'; page: IndexPage }
  | { kind: 'discard'; page: PublicPage }
  | { kind: 'merge-conflict'; page: PublicPage; message: string }

const CREATE_TEXT: Record<OwnerEntryKind, { title: string; label: string; confirm: string; hint?: string }> = {
  page: { title: 'Nueva página', label: 'Título', confirm: 'Crear página', hint: 'Nace sin publicar: solo vos la ves hasta que la publiques.' },
  group: { title: 'Nuevo grupo', label: 'Nombre del grupo', confirm: 'Crear grupo', hint: 'Un grupo es una sección del índice. Empieza con una página sin publicar.' },
  folder: { title: 'Nueva carpeta', label: 'Nombre de la carpeta', confirm: 'Crear carpeta', hint: 'Empieza con una página sin publicar.' },
}

/** The public site of a space: GitBook's layout over what Notia publishes.
 * The Owner, signed in from the computer that runs Notia, also edits it. */
export function PublicSpaceApp() {
  const [space, setSpace] = useState<PublicSpace | null>(null)
  const [spaceError, setSpaceError] = useState<string | null>(null)
  const [spaceVersion, setSpaceVersion] = useState(0)
  const [path, setPath] = useState(() => window.location.pathname)
  const [loaded, setLoaded] = useState<Loaded | null>(null)
  const [pageVersion, setPageVersion] = useState(0)
  const [theme, setTheme] = useState<Theme>(initialTheme)
  const [menuOpen, setMenuOpen] = useState(false)
  const [searchOpen, setSearchOpen] = useState(false)
  const [session, setSession] = useState<OwnerSession>({ available: false, owner: false })
  /** The server answered who this browser is (or could not). */
  const [sessionKnown, setSessionKnown] = useState(false)
  const [dialog, setDialog] = useState<OwnerDialog | null>(null)
  const [editing, setEditing] = useState(true)
  const [editorReload, setEditorReload] = useState(0)
  /** The AI chat panel: open, and loaded once it was opened (it keeps its turn while hidden). */
  const [chatOpen, setChatOpen] = useState(false)
  const [chatLoaded, setChatLoaded] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  /** What the editor last said of the open page's pending changes. */
  const [pendingOf, setPendingOf] = useState<{ path: string; pending: boolean } | null>(null)
  const editorRef = useRef<OwnerEditorController | null>(null)
  const indexTimerRef = useRef<number | undefined>(undefined)
  const owner = session.owner

  useEffect(() => {
    const controller = new AbortController()
    readOwnerSession(controller.signal)
      .then(setSession)
      .catch(() => undefined)
      .finally(() => { if (!controller.signal.aborted) setSessionKnown(true) })
    return () => controller.abort()
  }, [])

  useEffect(() => {
    const controller = new AbortController()
    readSpace(controller.signal)
      .then((next) => {
        setSpace(next)
        setSpaceError(null)
      })
      .catch((error: unknown) => {
        if (!controller.signal.aborted) setSpaceError(error instanceof Error ? error.message : 'El sitio no está disponible.')
      })
    return () => controller.abort()
  }, [spaceVersion])

  const home = space?.home ?? null
  /** The Owner's metrics have a page of their own, which no note has. */
  const onMetrics = path === METRICS_PATH
  const pagePath = onMetrics ? null : path === '/' ? home : path

  useEffect(() => {
    if (path === '/' && home) window.history.replaceState(null, '', home + window.location.hash)
  }, [path, home])

  useEffect(() => {
    if (!pagePath) return
    const controller = new AbortController()
    readPage(pagePath, controller.signal)
      .then((page) => {
        setLoaded((current) => {
          // A refresh of the same page keeps the reader where they were.
          if (current?.path !== pagePath) {
            const hash = window.location.hash.slice(1)
            window.requestAnimationFrame(() => (hash ? jumpTo(hash) : window.scrollTo({ top: 0 })))
          }
          return { path: pagePath, page, error: null }
        })
      })
      .catch((error: unknown) => {
        if (controller.signal.aborted) return
        setLoaded({ path: pagePath, page: null, error: error instanceof Error ? error.message : 'No se pudo abrir la página.' })
      })
    return () => controller.abort()
  }, [pagePath, pageVersion])

  useEffect(() => {
    const onPopState = () => setPath(window.location.pathname)
    window.addEventListener('popstate', onPopState)
    return () => window.removeEventListener('popstate', onPopState)
  }, [])

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
        event.preventDefault()
        setSearchOpen(true)
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [])

  useEffect(() => {
    if (!notice) return undefined
    const timer = window.setTimeout(() => setNotice(null), 6000)
    return () => window.clearTimeout(timer)
  }, [notice])

  useEffect(() => () => window.clearTimeout(indexTimerRef.current), [])

  const page = loaded?.path === pagePath ? loaded.page : null
  const pageError = loaded?.path === pagePath ? loaded.error : null

  useEffect(() => {
    if (space) document.title = onMetrics ? `Métricas · ${space.name}` : page ? `${page.title} · ${space.name}` : space.name
  }, [onMetrics, page, space])

  // Each page a reader opens counts in the Owner's metrics. This computer
  // (where the Owner signs in) does not send it; the server also leaves it out.
  const readerPageUrl = sessionKnown && !session.available ? page?.url ?? null : null
  useEffect(() => {
    if (readerPageUrl) recordVisit(readerPageUrl)
  }, [readerPageUrl])

  const navigate = useCallback((url: string) => {
    const [target, hash] = url.split('#')
    setMenuOpen(false)
    if (!target || target === window.location.pathname) {
      if (hash) {
        window.history.pushState(null, '', `#${hash}`)
        jumpTo(hash)
      }
      return
    }
    window.history.pushState(null, '', url)
    setPath(target)
  }, [])

  const toggleTheme = () => {
    const next: Theme = theme === 'dark' ? 'light' : 'dark'
    setTheme(next)
    try {
      window.localStorage.setItem(THEME_KEY, next)
    } catch {
      // The choice lasts for this visit.
    }
  }

  // --- The Owner -----------------------------------------------------------

  /** Saves what the editor holds before something changes the page from outside. */
  const saveEditor = useCallback(async () => {
    await editorRef.current?.flush()
  }, [])

  const refreshSite = useCallback(() => {
    setSpaceVersion((current) => current + 1)
    setPageVersion((current) => current + 1)
  }, [])

  /** The AI chat changed pages: the index, the page and the editor read them again. */
  const afterAssistantChange = useCallback(() => {
    setPendingOf(null)
    setEditorReload((value) => value + 1)
    refreshSite()
  }, [refreshSite])

  const toggleChat = () => {
    setChatLoaded(true)
    setChatOpen((open) => !open)
  }

  const signIn = async (username: string, password: string, remember: boolean) => {
    await signInOwner(username, password, remember)
    // The page comes again with what the editor needs.
    window.location.reload()
  }

  const signOut = async () => {
    try {
      await saveEditor()
    } catch {
      return
    }
    await signOutOwner().catch(() => undefined)
    window.location.reload()
  }

  const create = async (kind: OwnerEntryKind, folder: string, title: string, after?: string) => {
    const created = await createOwnerEntry(kind, folder, title, after)
    setDialog(null)
    setEditing(true)
    setSpaceVersion((current) => current + 1)
    navigate(created.url)
  }

  const askCreate = useCallback(async (entry: OwnerEntryKind, folder: string, after?: string) => {
    try {
      await saveEditor()
    } catch {
      return
    }
    setDialog({ kind: 'create', entry, folder, after })
  }, [saveEditor])

  const togglePublished = async (current: PublicPage) => {
    if (!current.path) return
    try {
      await saveEditor()
      const changed = await setOwnerPagePublished(current.path, Boolean(current.draft))
      setPendingOf({ path: changed.path, pending: changed.pending })
      setEditorReload((value) => value + 1)
      refreshSite()
      setNotice(current.draft ? 'Página publicada: los lectores ya la ven.' : 'La página volvió a ser un borrador.')
    } catch (error) {
      setNotice(error instanceof Error ? error.message : 'No se pudo cambiar la publicación.')
    }
  }

  /** Merge: the page's pending changes become what readers see. */
  const merge = async (current: PublicPage, force: boolean) => {
    const merged = await mergeOwnerChanges(current.path as string, force)
    setDialog(null)
    setPendingOf({ path: merged.path, pending: false })
    setEditorReload((value) => value + 1)
    refreshSite()
    setNotice(merged.warning ? `Cambios publicados. ${merged.warning}` : 'Cambios publicados: los lectores ya ven esta versión.')
  }

  const askMerge = async (current: PublicPage) => {
    try {
      await saveEditor()
    } catch {
      return
    }
    try {
      await merge(current, false)
    } catch (error) {
      if (error instanceof PublicSpaceError && error.status === 409) {
        setDialog({ kind: 'merge-conflict', page: current, message: error.message })
      } else {
        setNotice(error instanceof Error ? error.message : 'No se pudieron publicar los cambios.')
      }
    }
  }

  const askDiscard = async (current: PublicPage) => {
    try {
      await saveEditor()
    } catch {
      return
    }
    setDialog({ kind: 'discard', page: current })
  }

  const discard = async (current: PublicPage) => {
    const restored = await discardOwnerChanges(current.path as string)
    setDialog(null)
    setPendingOf({ path: restored.path, pending: false })
    setEditorReload((value) => value + 1)
    setPageVersion((value) => value + 1)
    setNotice('Cambios descartados: la página volvió a la versión publicada.')
  }

  const openPath = page?.path
  const openUrl = page?.url

  /** Deletes a page or a folder (from the bar, the index menu or a right click); Rust says which page to show next. */
  const removeEntry = async (target: IndexDeletion) => {
    await saveEditor()
    const deleted = target.kind === 'page' ? await deleteOwnerPage(target.path) : await deleteOwnerFolder(target.folder)
    setDialog(null)
    setSpaceVersion((value) => value + 1)
    const openGone = openPath !== undefined && (target.kind === 'page'
      ? openPath === target.path
      : openPath.toLowerCase().startsWith(`${target.folder.toLowerCase()}/`))
    if (!openGone) {
      // The open page may have other neighbours now.
      setPageVersion((value) => value + 1)
    } else if (deleted.url) {
      navigate(deleted.url)
    } else {
      window.history.pushState(null, '', '/')
      setPath('/')
    }
    if ('pages' in deleted) {
      setNotice(`Carpeta eliminada con ${deleted.pages === 1 ? '1 página' : `${deleted.pages} páginas`}: la anterior y la siguiente quedaron unidas.`)
    } else {
      setNotice('Página eliminada: la anterior y la siguiente quedaron unidas.')
    }
  }
  /** A new name for a page: Rust changes its title and file, so its address may change too. */
  const renamePage = async (target: IndexPage, title: string) => {
    await saveEditor()
    const renamed = await renameOwnerPage(target.path, title)
    setDialog(null)
    setSpaceVersion((value) => value + 1)
    if (openPath === target.path) {
      if (renamed.url !== openUrl) {
        window.history.replaceState(null, '', renamed.url + window.location.hash)
        setPath(renamed.url)
      }
      // The editor opens the page again, with its new heading.
      setEditorReload((value) => value + 1)
    }
    setPageVersion((value) => value + 1)
    setNotice('Nombre cambiado: el índice, la dirección de la página y las páginas de antes y de después se actualizaron.')
  }

  /** A page dragged in the index: Rust moves it and sets the reading order. */
  const movePage = useCallback(async (move: PageMove) => {
    try {
      await saveEditor()
      const moved = await moveOwnerPage(move)
      setSpaceVersion((value) => value + 1)
      if (openPath === move.path && moved.url !== openUrl) {
        // Its folder changed, and so did its address.
        window.history.replaceState(null, '', moved.url + window.location.hash)
        setPath(moved.url)
      } else {
        // The open page may have other neighbours now.
        setPageVersion((value) => value + 1)
      }
      setNotice('Página movida: la página siguiente y la anterior se actualizaron.')
    } catch (error) {
      setNotice(error instanceof Error ? error.message : 'No se pudo mover la página.')
    }
  }, [openPath, openUrl, saveEditor])

  /** A folder dragged in the index: Rust changes the reading order so it shows in its new place. */
  const moveFolder = useCallback(async (move: FolderMove) => {
    try {
      await saveEditor()
      await moveOwnerFolder(move)
      setSpaceVersion((value) => value + 1)
      // The open page may have other neighbours now.
      setPageVersion((value) => value + 1)
      setNotice('Carpeta movida: el orden de lectura se actualizó.')
    } catch (error) {
      setNotice(error instanceof Error ? error.message : 'No se pudo mover la carpeta.')
    }
  }, [saveEditor])

  const onEditorSaved = useCallback(() => {
    // Titles of the index and of the page follow the text.
    window.clearTimeout(indexTimerRef.current)
    indexTimerRef.current = window.setTimeout(() => setSpaceVersion((current) => current + 1), INDEX_REFRESH_DELAY_MS)
  }, [])

  // Pages are dragged, and pages and folders deleted from the index, only
  // while the open page is in the editor, not in «Vista previa».
  const canChangeIndex = owner && Boolean(openPath) && editing
  const indexEditing = useMemo<IndexEditing | null>(() => (owner
    ? {
      onAddPage: (folder) => void askCreate('page', folder),
      onAddFolder: (folder) => void askCreate('folder', folder),
      onAddGroup: () => {
        const root = space?.roots?.[0]
        if (root) void askCreate('group', root)
      },
      onMovePage: canChangeIndex ? (move) => void movePage(move) : null,
      onMoveFolder: canChangeIndex ? (move) => void moveFolder(move) : null,
      onDelete: canChangeIndex ? (target) => setDialog({ kind: 'delete', target }) : null,
      onRename: canChangeIndex ? (page) => setDialog({ kind: 'rename', page }) : null,
    }
    : null), [askCreate, canChangeIndex, moveFolder, movePage, owner, space?.roots])

  const currentUrl = page?.url ?? pagePath ?? ''
  const editable = owner && page?.path ? page : null
  const pending = editable ? (pendingOf && pendingOf.path === editable.path ? pendingOf.pending : Boolean(editable.pending)) : false

  return (
    <div className="ps-root" data-theme={theme} data-owner={owner || undefined} data-chat-open={(owner && chatOpen) || undefined} data-view={onMetrics ? 'metrics' : undefined}>
      <a className="ps-skip" href="#ps-content">Saltar al contenido</a>
      <header className="ps-header">
        <button type="button" className="ps-icon-button ps-menu-button" aria-label="Índice" aria-expanded={menuOpen} onClick={() => setMenuOpen((open) => !open)}>
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 4h11M2.5 8h11M2.5 12h11" /></svg>
        </button>
        <a className="ps-brand" href={home ?? '/'} onClick={(event) => { if (home) { event.preventDefault(); navigate(home) } }}>
          <span className="ps-brand-mark" aria-hidden="true">{(space?.name ?? 'N').trim().charAt(0).toUpperCase()}</span>
          <span className="ps-brand-name">{space?.name ?? ''}</span>
        </a>
        <button type="button" className="ps-search-trigger" onClick={() => setSearchOpen(true)} aria-label="Buscar (Ctrl + K)">
          <svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="4.5" /><path d="M10.5 10.5L14 14" /></svg>
          <span className="ps-search-trigger-label">Buscar…</span>
          <kbd>Ctrl K</kbd>
        </button>
        <button type="button" className="ps-icon-button" aria-label={theme === 'dark' ? 'Tema claro' : 'Tema oscuro'} onClick={toggleTheme}>
          {theme === 'dark' ? (
            <svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="8" cy="8" r="3" /><path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1 1M11.6 11.6l1 1M3.4 12.6l1-1M11.6 4.4l1-1" /></svg>
          ) : (
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M13 9.5A5.5 5.5 0 016.5 3a5.5 5.5 0 106.5 6.5z" /></svg>
          )}
        </button>
        {owner ? (
          <button
            type="button"
            className="ps-button ps-chat-toggle"
            aria-expanded={chatOpen}
            aria-controls="ps-wiki-chat"
            aria-label={chatOpen ? 'Cerrar el chat de IA' : 'Abrir el chat de IA'}
            title="Chat de IA de la wiki"
            onClick={toggleChat}
          >
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 1.5l1.4 3.6L13 6.5 9.4 7.9 8 11.5 6.6 7.9 3 6.5l3.6-1.4zM12.5 10.5l.6 1.4 1.4.6-1.4.6-.6 1.4-.6-1.4-1.4-.6 1.4-.6z" /></svg>
            <span className="ps-chat-toggle-label">IA</span>
          </button>
        ) : null}
        {owner ? (
          <div className="ps-account">
            <span className="ps-account-badge">Owner</span>
            <button
              type="button"
              className="ps-button ps-metrics-toggle"
              aria-label="Métricas de lectores"
              aria-current={onMetrics ? 'page' : undefined}
              title="Métricas de lectores"
              onClick={() => void saveEditor().then(() => navigate(METRICS_PATH)).catch(() => undefined)}
            >
              <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 13.5h11M4.5 11V8M8 11V4.5M11.5 11V6.5" /></svg>
              <span className="ps-metrics-toggle-label">Métricas</span>
            </button>
            <button type="button" className="ps-button" onClick={() => void signOut()}>Cerrar sesión</button>
          </div>
        ) : session.available ? (
          <button type="button" className="ps-button" onClick={() => setDialog({ kind: 'login' })}>Iniciar sesión</button>
        ) : null}
      </header>
      <div className="ps-layout">
        <aside className="ps-sidebar" data-open={menuOpen || undefined} aria-label="Índice del espacio">
          {space ? <SpaceSidebar groups={space.groups} currentUrl={currentUrl} onNavigate={navigate} editing={indexEditing} rootFolder={space.roots?.[0] ?? null} /> : null}
        </aside>
        {menuOpen ? <div className="ps-scrim" aria-hidden="true" onClick={() => setMenuOpen(false)} /> : null}
        <main
          id="ps-content"
          className="ps-main"
          data-editing={(editable && editing) || undefined}
          onClick={(event) => {
            const anchor = internalTarget(event)
            if (!anchor || (editable && editing)) return
            event.preventDefault()
            navigate(anchor.getAttribute('href') as string)
          }}
        >
          {editable ? (
            <div className="ps-owner-bar" role="toolbar" aria-label="Edición de la página">
              <span className="ps-status" data-draft={editable.draft || undefined}>{editable.draft ? 'Sin publicar' : 'Publicada'}</span>
              <div className="ps-owner-bar-actions">
                <button type="button" className="ps-button" aria-pressed={!editing} onClick={() => {
                  if (editing) {
                    void saveEditor().then(() => setPageVersion((current) => current + 1)).catch(() => undefined)
                  }
                  setEditing((value) => !value)
                }}>
                  {editing ? 'Vista previa' : 'Editar'}
                </button>
                <button type="button" className="ps-button" onClick={() => void askCreate('page', editable.folder ?? '', editable.path)}>
                  + Página siguiente
                </button>
                <button type="button" className={`ps-button${editable.draft ? ' ps-button--primary' : ''}`} onClick={() => void togglePublished(editable)}>
                  {editable.draft ? 'Publicar' : 'Despublicar'}
                </button>
                <button type="button" className="ps-button" onClick={() => setDialog({ kind: 'rename', page: { kind: 'page', path: editable.path as string, title: editable.title } })}>
                  Cambiar nombre
                </button>
                <button type="button" className="ps-button ps-button--danger" onClick={() => setDialog({ kind: 'delete', target: { kind: 'page', path: editable.path as string, title: editable.title } })}>
                  Eliminar
                </button>
              </div>
            </div>
          ) : null}
          {editable && pending ? (
            <div className="ps-pending" role="status">
              <p className="ps-pending-text">
                <strong>Cambios sin publicar.</strong> Quedan guardados en esta computadora. Los lectores siguen viendo la versión publicada hasta que toques Merge.
              </p>
              <div className="ps-pending-actions">
                <button type="button" className="ps-button" onClick={() => void askDiscard(editable)}>Descartar cambios</button>
                <button type="button" className="ps-button ps-button--primary" onClick={() => void askMerge(editable)}>Merge</button>
              </div>
            </div>
          ) : null}
          {onMetrics ? (
            owner ? (
              <MetricsPage />
            ) : sessionKnown ? (
              <div className="ps-state">
                <h1>Métricas de lectores</h1>
                <p>Solo el Owner ve las métricas, con la sesión iniciada desde la computadora que corre Notia.</p>
                {home ? <a href={home} onClick={(event) => { event.preventDefault(); navigate(home) }}>Ir al inicio</a> : null}
              </div>
            ) : (
              <div className="ps-loading" role="status" aria-label="Cargando"><span /><span /><span /></div>
            )
          ) : spaceError ? (
            <div className="ps-state" role="alert"><h1>Sitio no disponible</h1><p>{spaceError}</p></div>
          ) : space && !home ? (
            <div className="ps-state">
              <h1>{space.name}</h1>
              <p>Este espacio todavía no tiene páginas publicadas.</p>
              {owner && space.roots?.[0] ? <button type="button" className="ps-button ps-button--primary" onClick={() => void askCreate('page', space.roots?.[0] ?? '')}>Crear la primera página</button> : null}
            </div>
          ) : pageError ? (
            <div className="ps-state" role="alert">
              <h1>Página no encontrada</h1>
              <p>{pageError}</p>
              {home ? <a href={home}>Ir al inicio</a> : null}
            </div>
          ) : editable && editing ? (
            <Suspense fallback={<div className="ps-loading" role="status" aria-label="Abriendo el editor"><span /><span /><span /></div>}>
              {editable.trail.length > 0 ? <p className="ps-breadcrumb ps-editor-breadcrumb">{editable.trail.join(' / ')}</p> : null}
              <OwnerPageEditor
                key={editable.path}
                path={editable.path as string}
                title={editable.title}
                theme={theme}
                reloadKey={editorReload}
                controllerRef={editorRef}
                onSaved={onEditorSaved}
                onPendingChange={(value) => setPendingOf({ path: editable.path as string, pending: value })}
                onError={setNotice}
              />
            </Suspense>
          ) : page ? (
            <PageArticle page={page} dark={theme === 'dark'} onNavigate={navigate} />
          ) : (
            <div className="ps-loading" role="status" aria-label="Cargando">
              <span /><span /><span />
            </div>
          )}
        </main>
        <aside className="ps-aside">{page && !(editable && editing) ? <PageOutline outline={page.outline} onJump={(id) => { window.history.replaceState(null, '', `#${id}`); jumpTo(id) }} /> : null}</aside>
      </div>
      {owner && chatLoaded ? (
        <aside id="ps-wiki-chat" className="ps-chat-panel" aria-label="Chat de IA de la wiki" hidden={!chatOpen}>
          <Suspense fallback={<div className="ps-loading" role="status" aria-label="Abriendo el chat"><span /><span /><span /></div>}>
            <WikiAssistantChat
              theme={theme}
              openPage={openPath ?? null}
              openPageTitle={editable ? editable.title : null}
              onBeforeTurn={saveEditor}
              onDataChanged={afterAssistantChange}
              onClose={() => setChatOpen(false)}
            />
          </Suspense>
        </aside>
      ) : null}
      {searchOpen ? <SearchDialog onClose={() => setSearchOpen(false)} onNavigate={navigate} /> : null}
      {notice ? <div className="ps-notice" role="status">{notice}</div> : null}
      {dialog?.kind === 'login' ? <LoginDialog rememberedUsername={session.username ?? null} onSignIn={signIn} onClose={() => setDialog(null)} /> : null}
      {dialog?.kind === 'create' ? (
        <NameDialog
          title={dialog.after ? 'Nueva página siguiente' : CREATE_TEXT[dialog.entry].title}
          label={CREATE_TEXT[dialog.entry].label}
          confirmLabel={CREATE_TEXT[dialog.entry].confirm}
          hint={dialog.after ? 'Va justo después de esta página. Nace sin publicar.' : CREATE_TEXT[dialog.entry].hint}
          onSubmit={(name) => create(dialog.entry, dialog.folder, name, dialog.after)}
          onClose={() => setDialog(null)}
        />
      ) : null}
      {dialog?.kind === 'merge-conflict' ? (
        <ConfirmDialog
          title="La página cambió en Notia"
          message={`${dialog.message} Lo que se cambió en Notia se pierde.`}
          confirmLabel="Reemplazar y publicar"
          busyLabel="Publicando…"
          tone="primary"
          onConfirm={() => merge(dialog.page, true)}
          onClose={() => setDialog(null)}
        />
      ) : null}
      {dialog?.kind === 'discard' ? (
        <ConfirmDialog
          title="Descartar los cambios"
          message={`Se borran los cambios sin publicar de «${dialog.page.title}». La página vuelve a la versión que ven los lectores.`}
          confirmLabel="Descartar"
          busyLabel="Descartando…"
          onConfirm={() => discard(dialog.page)}
          onClose={() => setDialog(null)}
        />
      ) : null}
      {dialog?.kind === 'rename' ? (
        <NameDialog
          title="Cambiar nombre"
          label="Nombre de la página"
          confirmLabel="Cambiar nombre"
          busyLabel="Cambiando…"
          hint="Cambia el título de la página y el nombre de su archivo, así que también su dirección. Se aplica ya, sin esperar a Merge."
          initialName={dialog.page.title}
          onSubmit={(name) => renamePage(dialog.page, name)}
          onClose={() => setDialog(null)}
        />
      ) : null}
      {dialog?.kind === 'delete' ? (
        <ConfirmDialog
          title={dialog.target.kind === 'page' ? 'Eliminar la página' : 'Eliminar la carpeta'}
          message={dialog.target.kind === 'page'
            ? `«${dialog.target.title}» se elimina de la biblioteca. Las páginas de antes y de después quedan unidas.`
            : `La carpeta «${dialog.target.title}» se elimina de la biblioteca con todo lo que tiene: sus páginas, sus subcarpetas y sus archivos. Las páginas de antes y de después quedan unidas. No se puede deshacer.`}
          confirmLabel={dialog.target.kind === 'page' ? 'Eliminar' : 'Eliminar carpeta'}
          onConfirm={() => removeEntry(dialog.target)}
          onClose={() => setDialog(null)}
        />
      ) : null}
    </div>
  )
}
