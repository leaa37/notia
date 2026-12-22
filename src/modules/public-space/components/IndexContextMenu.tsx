import { useEffect, useLayoutEffect, useRef, type KeyboardEvent as ReactKeyboardEvent } from 'react'

/** A page or a folder of the index the Owner renames or deletes. */
export type IndexDeletion =
  | { kind: 'page'; path: string; title: string }
  | { kind: 'folder'; folder: string; title: string }

/** A page of the index. */
export type IndexPage = Extract<IndexDeletion, { kind: 'page' }>

/** The menu open over a row of the index, where it was asked for. */
export interface IndexMenu {
  x: number
  y: number
  target: IndexDeletion
  /** What had the focus, to give it back when the menu closes with Escape. */
  returnFocus: HTMLElement | null
}

interface IndexContextMenuProps {
  menu: IndexMenu
  /** `null` when pages cannot be renamed. */
  onRename: ((page: IndexPage) => void) | null
  onDelete: (target: IndexDeletion) => void
  onClose: () => void
}

const EDGE = 8

/** Arrow keys, Home and End move between the items of the menu. */
function moveFocus(event: ReactKeyboardEvent<HTMLDivElement>) {
  const items = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'))
  const current = items.indexOf(document.activeElement as HTMLButtonElement)
  const next = {
    ArrowDown: (current + 1) % items.length,
    ArrowUp: (current - 1 + items.length) % items.length,
    Home: 0,
    End: items.length - 1,
  }[event.key]
  if (next === undefined) return
  event.preventDefault()
  items[next]?.focus()
}

/**
 * The menu of a right click (or a long press, or Shift+F10) on the index:
 * rename a page, delete the page or the folder. It stays inside the
 * window, takes the focus and closes with Escape, a press elsewhere or the
 * window moving.
 */
export function IndexContextMenu({ menu, onRename, onDelete, onClose }: IndexContextMenuProps) {
  const ref = useRef<HTMLDivElement>(null)

  useLayoutEffect(() => {
    const element = ref.current
    if (!element) return
    const box = element.getBoundingClientRect()
    element.style.left = `${Math.max(EDGE, Math.min(menu.x, window.innerWidth - box.width - EDGE))}px`
    element.style.top = `${Math.max(EDGE, Math.min(menu.y, window.innerHeight - box.height - EDGE))}px`
    element.querySelector<HTMLButtonElement>('button')?.focus()
  }, [menu])

  useEffect(() => {
    const outside = (event: Event) => {
      if (!ref.current?.contains(event.target as Node)) onClose()
    }
    const key = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      onClose()
      menu.returnFocus?.focus()
    }
    window.addEventListener('pointerdown', outside, true)
    window.addEventListener('keydown', key)
    window.addEventListener('resize', onClose)
    window.addEventListener('scroll', outside, true)
    return () => {
      window.removeEventListener('pointerdown', outside, true)
      window.removeEventListener('keydown', key)
      window.removeEventListener('resize', onClose)
      window.removeEventListener('scroll', outside, true)
    }
  }, [menu, onClose])

  const { target } = menu
  const choose = (action: () => void) => {
    onClose()
    action()
  }
  return (
    <div
      ref={ref}
      className="ps-add-menu ps-context-menu"
      role="menu"
      aria-label={target.title}
      style={{ left: menu.x, top: menu.y }}
      onKeyDown={moveFocus}
    >
      {target.kind === 'page' && onRename ? (
        <button type="button" role="menuitem" onClick={() => choose(() => onRename(target))}>
          Cambiar nombre
        </button>
      ) : null}
      <button type="button" role="menuitem" className="ps-menu-danger" onClick={() => choose(() => onDelete(target))}>
        {target.kind === 'page' ? 'Eliminar página' : 'Eliminar carpeta'}
      </button>
    </div>
  )
}
