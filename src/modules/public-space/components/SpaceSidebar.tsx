import { useCallback, useEffect, useRef, useState, type MouseEvent as ReactMouseEvent } from 'react'
import type { FolderMove, PageMove, PublicNavEntry, PublicNavGroup } from '../services/publicSpaceClient'
import { IndexContextMenu, type IndexDeletion, type IndexMenu, type IndexPage } from './IndexContextMenu'
import { ghostTransform, useIndexDrag } from './useIndexDrag'

function containsUrl(entry: PublicNavEntry, url: string): boolean {
  return entry.url === url || entry.children.some((child) => containsUrl(child, url))
}

/** What the signed-in Owner can add, move and delete from the index. */
export interface IndexEditing {
  onAddPage: (folder: string) => void
  onAddFolder: (folder: string) => void
  onAddGroup: () => void
  /** `null` in «Vista previa»: the index shows no grips. */
  onMovePage: ((move: PageMove) => void) | null
  /** A folder or group dragged among its siblings; `null` in «Vista previa». */
  onMoveFolder: ((move: FolderMove) => void) | null
  /** `null` in «Vista previa»: no right-click menu nor «Eliminar carpeta». */
  onDelete: ((target: IndexDeletion) => void) | null
  /** «Cambiar nombre» of a page in the right-click menu; `null` in «Vista previa». */
  onRename: ((page: IndexPage) => void) | null
}

/** The `data-entry-*` a row carries so its right-click menu knows what it renames or deletes. */
function entryData(kind: IndexDeletion['kind'], path: string | null | undefined, title: string, editing: IndexEditing | null) {
  return editing?.onDelete && path ? { 'data-entry-kind': kind, 'data-entry-path': path, 'data-entry-title': title } : {}
}

/** The page or folder of the index row that holds `element` (its `data-entry-*`). */
function entryAt(element: Element | null): { target: IndexDeletion; row: HTMLElement } | null {
  const row = element?.closest<HTMLElement>('[data-entry-kind]') ?? null
  const kind = row?.dataset.entryKind
  const path = row?.dataset.entryPath
  const title = row?.dataset.entryTitle ?? ''
  if (!row || !path) return null
  if (kind === 'page') return { row, target: { kind: 'page', path, title } }
  if (kind === 'folder') return { row, target: { kind: 'folder', folder: path, title } }
  return null
}

type GripProps = ReturnType<typeof useIndexDrag>['gripProps']

/** The Owner's tags of an entry, as Rust sets them: a page, or a page
 * inside the folder or group, waits for Merge or to be published. */
function WaitingTags({ waiting, folder }: { waiting: { merge?: boolean; unpublished?: boolean }; folder: boolean }) {
  if (!waiting.merge && !waiting.unpublished) return null
  return (
    <span className="ps-nav-tags">
      {waiting.merge ? (
        <span className="ps-nav-tag" data-tag="merge" title={folder ? 'Adentro hay páginas con cambios esperando Merge' : 'Tiene cambios esperando Merge'}>Merge</span>
      ) : null}
      {waiting.unpublished ? (
        <span className="ps-nav-tag" data-tag="unpublished" title={folder ? 'Adentro hay páginas sin publicar' : 'Solo la ves vos: falta publicarla'}>Sin publicar</span>
      ) : null}
    </span>
  )
}

function GripIcon() {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      <circle cx="6" cy="4" r="1" /><circle cx="10" cy="4" r="1" />
      <circle cx="6" cy="8" r="1" /><circle cx="10" cy="8" r="1" />
      <circle cx="6" cy="12" r="1" /><circle cx="10" cy="12" r="1" />
    </svg>
  )
}

function PlusIcon() {
  return <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M8 3v10M3 8h10" /></svg>
}

/** «+» of a folder or group: a page or a folder inside it and, while
 * editing, deleting the folder. A visible button with a small menu, so a
 * finger reaches it as well as a pointer (and the right click is not the
 * only way to delete). */
function AddMenu({ label, folder, editing }: { label: string; folder: string; editing: IndexEditing }) {
  const [open, setOpen] = useState(false)
  const rootRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    if (!open) return undefined
    const close = (event: Event) => {
      if (event instanceof KeyboardEvent ? event.key === 'Escape' : !rootRef.current?.contains(event.target as Node)) setOpen(false)
    }
    window.addEventListener('pointerdown', close)
    window.addEventListener('keydown', close)
    return () => {
      window.removeEventListener('pointerdown', close)
      window.removeEventListener('keydown', close)
    }
  }, [open])

  const choose = (action: (folder: string) => void) => {
    setOpen(false)
    action(folder)
  }

  const { onDelete } = editing
  const menuLabel = onDelete ? `Agregar o eliminar en ${label}` : `Agregar en ${label}`
  return (
    <div className="ps-add" ref={rootRef}>
      <button type="button" className="ps-nav-toggle ps-add-button" aria-label={menuLabel} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((value) => !value)}>
        <PlusIcon />
      </button>
      {open ? (
        <div className="ps-add-menu" role="menu" aria-label={menuLabel}>
          <button type="button" role="menuitem" onClick={() => choose(editing.onAddPage)}>Nueva página</button>
          <button type="button" role="menuitem" onClick={() => choose(editing.onAddFolder)}>Nueva carpeta</button>
          {onDelete ? (
            <button type="button" role="menuitem" className="ps-menu-danger" onClick={() => {
              setOpen(false)
              onDelete({ kind: 'folder', folder, title: label })
            }}>Eliminar carpeta</button>
          ) : null}
        </div>
      ) : null}
    </div>
  )
}

/** The grip of a folder or a group: it moves among the pages and folders of its level. */
function FolderGrip({ folder, title, grip }: { folder: string; title: string; grip: GripProps }) {
  return (
    <button
      type="button"
      className="ps-nav-grip"
      aria-label={`Mover la carpeta ${title}`}
      title="Arrastrá para cambiar el orden de la carpeta. Con el teclado: flechas arriba y abajo."
      {...grip('folder', folder, title)}
    >
      <GripIcon />
    </button>
  )
}

interface EntryProps {
  entry: PublicNavEntry
  currentUrl: string
  depth: number
  onNavigate: (url: string) => void
  editing: IndexEditing | null
  /** The Owner's grip, to drag the page or the folder; `null` for a reader and in «Vista previa». */
  grip: GripProps | null
  dragged: string | null
}

function NavItem({ entry, currentUrl, depth, onNavigate, editing, grip, dragged }: EntryProps) {
  const hasChildren = entry.children.length > 0
  const inside = hasChildren && containsUrl(entry, currentUrl)
  const [open, setOpen] = useState(inside)
  const [wasInside, setWasInside] = useState(inside)
  // Opening a page opens the sections that hold it.
  if (inside !== wasInside) {
    setWasInside(inside)
    if (inside) setOpen(true)
  }
  const active = entry.url === currentUrl
  const draftClass = entry.draft ? ' ps-nav-link--draft' : ''
  const label = entry.url ? (
    <a
      href={entry.url}
      className={`ps-nav-link${draftClass}`}
      aria-current={active ? 'page' : undefined}
      title={entry.draft ? 'Sin publicar: solo la ves vos' : undefined}
      onClick={(event) => {
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.button !== 0) return
        event.preventDefault()
        onNavigate(entry.url as string)
        if (hasChildren) setOpen(true)
      }}
    >
      {entry.title}
    </a>
  ) : (
    <button type="button" className="ps-nav-link ps-nav-folder" aria-expanded={open} onClick={() => setOpen((value) => !value)}>
      {entry.title}
    </button>
  )
  // A folder row takes pages; a page row moves, and others go next to it.
  const pagePath = grip && entry.path && !entry.folder ? entry.path : null
  const dropFolder = grip && entry.folder ? entry.folder : undefined
  return (
    <li className="ps-nav-item" data-depth={depth}>
      <div
        className="ps-nav-row"
        data-active={active || undefined}
        data-drop-page={pagePath ?? undefined}
        data-drop-folder={dropFolder}
        data-dragging={((pagePath ?? dropFolder) !== undefined && (pagePath ?? dropFolder) === dragged) || undefined}
        {...(entry.folder ? entryData('folder', entry.folder, entry.title, editing) : entryData('page', entry.path, entry.title, editing))}
      >
        {pagePath && grip ? (
          <button
            type="button"
            className="ps-nav-grip"
            aria-label={`Mover ${entry.title}`}
            title="Arrastrá para mover la página. Con el teclado: flechas arriba y abajo."
            {...grip('page', pagePath, entry.title)}
          >
            <GripIcon />
          </button>
        ) : dropFolder && grip ? (
          <FolderGrip folder={dropFolder} title={entry.title} grip={grip} />
        ) : grip ? <span className="ps-nav-grip-space" aria-hidden="true" /> : null}
        {label}
        <WaitingTags waiting={entry} folder={Boolean(entry.folder)} />
        {editing && entry.folder ? <AddMenu label={entry.title} folder={entry.folder} editing={editing} /> : null}
        {hasChildren ? (
          <button
            type="button"
            className="ps-nav-toggle"
            aria-expanded={open}
            aria-label={open ? `Contraer ${entry.title}` : `Expandir ${entry.title}`}
            onClick={() => setOpen((value) => !value)}
          >
            <svg viewBox="0 0 16 16" aria-hidden="true"><path d="M6 4l4 4-4 4" /></svg>
          </button>
        ) : null}
      </div>
      {hasChildren && open ? (
        <ul className="ps-nav-children">
          {entry.children.map((child, index) => (
            <NavItem key={`${child.url ?? child.title}-${index}`} entry={child} currentUrl={currentUrl} depth={depth + 1} onNavigate={onNavigate} editing={editing} grip={grip} dragged={dragged} />
          ))}
        </ul>
      ) : null}
    </li>
  )
}

interface SpaceSidebarProps {
  groups: PublicNavGroup[]
  currentUrl: string
  onNavigate: (url: string) => void
  /** The Owner's additions; `null` for a reader. */
  editing?: IndexEditing | null
  /** Where the Owner's loose pages go: the space's first folder. */
  rootFolder?: string | null
}

/** The index of the space, as GitBook's left column. */
export function SpaceSidebar({ groups, currentUrl, onNavigate, editing = null, rootFolder = null }: SpaceSidebarProps) {
  const { navRef, ghostRef, dragged, gripProps } = useIndexDrag(
    (move) => editing?.onMovePage?.(move),
    (move) => editing?.onMoveFolder?.(move),
  )
  const grip = editing?.onMovePage ? gripProps : null
  const onDelete = editing?.onDelete ?? null
  const [menu, setMenu] = useState<IndexMenu | null>(null)
  const closeMenu = useCallback(() => setMenu(null), [])
  // A right click, a long press (Chromium sends it as `contextmenu`) or
  // Shift+F10 on a row: its menu (rename, delete) instead of the browser's.
  const openMenu = (event: ReactMouseEvent) => {
    const found = onDelete ? entryAt(event.target as Element) : null
    if (!found) return
    event.preventDefault()
    let { clientX: x, clientY: y } = event
    if (x === 0 && y === 0) {
      // From the keyboard: under the row.
      const box = found.row.getBoundingClientRect()
      x = box.left + 16
      y = box.bottom
    }
    setMenu({ x, y, target: found.target, returnFocus: document.activeElement instanceof HTMLElement ? document.activeElement : null })
  }
  return (
    <nav className="ps-nav" aria-label="Índice" ref={navRef} data-dragging={dragged ? true : undefined} onContextMenu={openMenu}>
      {groups.map((group, index) => (
        <section key={`${group.title ?? 'inicio'}-${index}`} className="ps-nav-group">
          {group.title ? (
            <div
              className="ps-nav-group-head"
              data-drop-folder={(grip && group.folder) || undefined}
              data-drop-inside-only={(grip && group.folder) ? '' : undefined}
              data-dragging={(group.folder && group.folder === dragged?.path) || undefined}
              {...entryData('folder', group.folder, group.title, editing)}
            >
              {grip && group.folder ? <FolderGrip folder={group.folder} title={group.title} grip={grip} /> : null}
              <h2 className="ps-nav-group-title">{group.title}</h2>
              <WaitingTags waiting={group} folder />
              {editing && group.folder ? <AddMenu label={group.title} folder={group.folder} editing={editing} /> : null}
            </div>
          ) : null}
          <ul className="ps-nav-list">
            {group.entries.map((entry, entryIndex) => (
              <NavItem key={`${entry.url ?? entry.title}-${entryIndex}`} entry={entry} currentUrl={currentUrl} depth={0} onNavigate={onNavigate} editing={editing} grip={grip} dragged={dragged?.path ?? null} />
            ))}
          </ul>
        </section>
      ))}
      {editing && rootFolder ? (
        <div className="ps-nav-owner-actions">
          <button type="button" className="ps-owner-link" onClick={() => editing.onAddPage(rootFolder)}><PlusIcon />Nueva página</button>
          <button type="button" className="ps-owner-link" onClick={editing.onAddGroup}><PlusIcon />Nuevo grupo</button>
        </div>
      ) : null}
      {menu && onDelete ? <IndexContextMenu menu={menu} onRename={editing?.onRename ?? null} onDelete={onDelete} onClose={closeMenu} /> : null}
      {dragged ? <div className="ps-drag-ghost" ref={ghostRef} aria-hidden="true" style={{ transform: ghostTransform(dragged.x, dragged.y) }}>{dragged.title}</div> : null}
    </nav>
  )
}
