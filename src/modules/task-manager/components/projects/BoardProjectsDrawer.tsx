import {
  useEffect,
  useId,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react'
import '../../styles/taskManagerTokens.css'
import '../../styles/taskBoardProjects.css'
import type { TaskPaletteColor } from '../../types/taskBoardTypes'
import type { Board } from '../../types/taskManagerTypes'

export interface BoardProjectsDrawerProps {
  open: boolean
  board: Board | null
  palette: TaskPaletteColor[]
  onClose: () => void
  onAddProject: (name: string, color: string) => Promise<void>
  onRemoveProject: (name: string) => Promise<void>
}

const FOCUSABLE = 'button:not(:disabled), input:not(:disabled), [tabindex]:not([tabindex="-1"])'
const TRASH_PATH = 'M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3'
const FOLDER_PATH = 'M3 6.5A1.5 1.5 0 0 1 4.5 5H9l2 2.5h8.5A1.5 1.5 0 0 1 21 9v9.5a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 18.5z'

/**
 * Comparison key for the duplicate warning only (Rust decides): case and
 * accents do not count.
 */
function nameKey(value: string): string {
  return value.normalize('NFD').replace(/[̀-ͯ]/g, '').replace(/\s+/g, ' ').trim().toLowerCase()
}

function errorMessage(error: unknown, fallback: string): string {
  return error instanceof Error && error.message.trim() ? error.message : fallback
}

function sameColor(a: string, b: string): boolean {
  return a.trim().toLowerCase() === b.trim().toLowerCase()
}

function Icon({ path, size = 14, strokeWidth = 2 }: { path: string; size?: number; strokeWidth?: number }) {
  return (
    <svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={strokeWidth} strokeLinecap="round" strokeLinejoin="round">
      <path d={path} />
    </svg>
  )
}

export function BoardProjectsDrawer(props: BoardProjectsDrawerProps) {
  if (!props.open || !props.board) return null
  return <BoardProjectsDrawerBody {...props} board={props.board} />
}

function BoardProjectsDrawerBody({
  board,
  palette,
  onClose,
  onAddProject,
  onRemoveProject,
}: BoardProjectsDrawerProps & { board: Board }) {
  const ids = useId()
  const [projectName, setProjectName] = useState('')
  const [projectColor, setProjectColor] = useState(board.nextProjectColor)
  const [seenNextColor, setSeenNextColor] = useState(board.nextProjectColor)
  if (seenNextColor !== board.nextProjectColor) {
    setSeenNextColor(board.nextProjectColor)
    setProjectColor(board.nextProjectColor)
  }
  const [projectPending, setProjectPending] = useState(false)
  const [removingProject, setRemovingProject] = useState<string | null>(null)
  const [projectError, setProjectError] = useState<string | null>(null)

  const asideRef = useRef<HTMLElement | null>(null)
  const projectInputRef = useRef<HTMLInputElement | null>(null)
  const overlayPressRef = useRef(false)

  // Focus goes into the panel when it opens and back where it was when it closes.
  useEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null
    ;(projectInputRef.current ?? asideRef.current)?.focus({ preventScroll: true })
    return () => {
      if (previous && document.contains(previous)) previous.focus({ preventScroll: true })
    }
  }, [])

  const projectTrimmed = projectName.trim()
  const projectDuplicate = projectTrimmed !== '' && board.projects.some((project) => nameKey(project.name) === nameKey(projectTrimmed))
  const canAddProject = projectTrimmed !== '' && !projectDuplicate && !projectPending && projectColor !== ''

  const addProject = async () => {
    if (!canAddProject) return
    setProjectPending(true)
    setProjectError(null)
    try {
      await onAddProject(projectTrimmed, projectColor)
      setProjectName('')
    } catch (error) {
      setProjectError(errorMessage(error, 'No se pudo agregar el proyecto.'))
    } finally {
      setProjectPending(false)
    }
  }

  const removeProject = async (name: string) => {
    setRemovingProject(name)
    setProjectError(null)
    try {
      await onRemoveProject(name)
    } catch (error) {
      setProjectError(errorMessage(error, 'No se pudo eliminar el proyecto.'))
    } finally {
      setRemovingProject(null)
    }
  }

  const handleEnter = (action: () => Promise<void>) => (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key !== 'Enter') return
    event.preventDefault()
    void action()
  }

  const handlePanelKeys = (event: ReactKeyboardEvent<HTMLElement>) => {
    if (event.key === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      onClose()
      return
    }
    if (event.key !== 'Tab' || !asideRef.current) return
    const focusable = Array.from(asideRef.current.querySelectorAll<HTMLElement>(FOCUSABLE))
    if (focusable.length === 0) return
    const first = focusable[0]
    const last = focusable[focusable.length - 1]
    if (event.shiftKey && (document.activeElement === first || document.activeElement === asideRef.current)) {
      event.preventDefault()
      last.focus()
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault()
      first.focus()
    }
  }

  const handleColorKeys = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(event.key) || palette.length === 0) return
    event.preventDefault()
    const index = Math.max(0, palette.findIndex((item) => sameColor(item.color, projectColor)))
    const step = event.key === 'ArrowRight' || event.key === 'ArrowDown' ? 1 : -1
    const next = (index + step + palette.length) % palette.length
    setProjectColor(palette[next].color)
    event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]')[next]?.focus()
  }

  const anyColorChecked = palette.some((item) => sameColor(item.color, projectColor))

  return (
    <>
      <div
        aria-hidden="true"
        className="tbp-overlay"
        onPointerDown={(event) => { overlayPressRef.current = event.target === event.currentTarget }}
        onClick={(event) => {
          // A click that did not start on the overlay (Android's phantom click
          // after the tap that opened the panel) does not close it.
          if (overlayPressRef.current && event.target === event.currentTarget) onClose()
          overlayPressRef.current = false
        }}
      />
      <aside
        ref={asideRef}
        className="tbp-drawer"
        role="dialog"
        aria-modal="true"
        aria-label="Proyectos del tablero"
        tabIndex={-1}
        onKeyDown={handlePanelKeys}
      >
        <div className="tbp-header">
          <div className="tbp-heading">
            <span className="tbp-eyebrow">Proyectos del tablero</span>
            <h2 className="tbp-title">{board.name}</h2>
          </div>
          <button type="button" className="tbp-icon-button" aria-label="Cerrar panel" onClick={onClose}>
            <Icon path="M6 6l12 12M18 6L6 18" strokeWidth={2.2} />
          </button>
        </div>

        <div className="tbp-body">
          <div className="tbp-add tbp-add--projects">
            <label htmlFor={`${ids}-project`} className="tbp-label">Agregar proyecto</label>
            <div className="tbp-add-row">
              <input
                ref={projectInputRef}
                id={`${ids}-project`}
                className="tbp-input"
                placeholder="Nombre del proyecto"
                value={projectName}
                onChange={(event) => { setProjectName(event.target.value); setProjectError(null) }}
                onKeyDown={handleEnter(addProject)}
                aria-invalid={projectDuplicate}
              />
              <button
                type="button"
                className="tbp-add-button"
                disabled={!canAddProject}
                aria-busy={projectPending}
                onClick={() => void addProject()}
              >
                <Icon path="M12 5v14M5 12h14" strokeWidth={2.4} />
                Agregar
              </button>
            </div>
            <div role="radiogroup" aria-label="Color del proyecto" className="tbp-swatches" onKeyDown={handleColorKeys}>
              <span className="tbp-swatches-label" aria-hidden="true">Color</span>
              {palette.map((item, index) => {
                const checked = sameColor(item.color, projectColor)
                return (
                  <button
                    key={item.color}
                    type="button"
                    role="radio"
                    aria-checked={checked}
                    aria-label={item.name}
                    tabIndex={checked || (!anyColorChecked && index === 0) ? 0 : -1}
                    className={`tbp-swatch${checked ? ' is-checked' : ''}`}
                    style={{ background: item.color, '--tbp-swatch': item.color } as CSSProperties}
                    onClick={() => setProjectColor(item.color)}
                  />
                )
              })}
            </div>
            {projectDuplicate ? <span className="tbp-warning tbp-pop" role="status">Ya existe un proyecto con ese nombre.</span> : null}
            {projectError ? <span className="tbp-error" role="alert">{projectError}</span> : null}
          </div>
          {board.projects.length > 0 ? (
            <ul className="tbp-list" aria-label="Proyectos del tablero">
              {board.projects.map((project) => (
                <li key={project.name} className="tbp-row">
                  <span
                    className="tbp-project-tile tbp-pop"
                    style={{ color: project.color, background: `color-mix(in srgb, ${project.color} 14%, transparent)` } as CSSProperties}
                    aria-hidden="true"
                  >
                    <Icon path={FOLDER_PATH} size={16} />
                  </span>
                  <span className="tbp-row-text">
                    <span className="tbp-row-name">{project.name}</span>
                    <span className="tbp-row-sub">{project.taskCount === 1 ? '1 tarea' : `${project.taskCount} tareas`}</span>
                  </span>
                  <button
                    type="button"
                    className="tbp-delete tbp-reveal"
                    aria-label={`Eliminar el proyecto ${project.name}`}
                    disabled={removingProject !== null}
                    aria-busy={removingProject === project.name}
                    onClick={() => void removeProject(project.name)}
                  >
                    <Icon path={TRASH_PATH} size={15} />
                  </button>
                </li>
              ))}
            </ul>
          ) : (
            <p className="tbp-empty">Todavía no hay proyectos en este tablero.</p>
          )}
          <span className="tbp-hint">Al eliminar un proyecto, sus tareas quedan sin proyecto.</span>
        </div>
      </aside>
    </>
  )
}
