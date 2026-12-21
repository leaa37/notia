import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react'
import type { Board, TaskItem } from '../../types/taskManagerTypes'
import { buildBoardColumns, buildTaskIndex, subtaskProgress, type BoardColumnModel } from '../card/taskDisplay'
import { flashSignalFor, isLeaving, useTaskInteractions } from '../card/taskInteractions'
import type { TaskBoardActions, TaskViewData } from '../card/taskViewTypes'
import { PhoneCard } from './PhoneCard'
import { usePhoneTaskSheet } from './usePhoneTaskSheet'
import { PhoneIcon } from './phoneIcons'

export interface PhoneBoardProps extends TaskViewData, TaskBoardActions {
  board: Board
  /** The header (board, search, views) with the column chips inside. */
  renderHeader: (chips: ReactNode) => ReactNode
  onOpenDetail: (taskPath: string) => void
}

/** A horizontal swipe longer than this changes the column. */
const SWIPE_MIN_PX = 60
const SWIPE_MAX_DRIFT_PX = 50
/** Finished and cancelled tasks a column shows, and how many more each «Ver más» brings. */
const CLOSED_PAGE = 20
const NO_SUBTASKS: TaskItem[] = []

/** Column the board opens on: what is in progress, else the first one with open tasks. */
function initialColumn(columns: BoardColumnModel[]): number {
  const running = columns.findIndex((column) => column.key === 'in-progress' && column.count > 0)
  if (running >= 0) return running
  return Math.max(0, columns.findIndex((column) => column.count > 0 && !column.archived))
}

/** The Tablero on a phone: one state at a time, chips and swipes to change it. */
export function PhoneBoard({ board, boards, columns: states, lists, tasks, visible, flashTaskId, onNewTask, renderHeader, onOpenDetail, ...boardActions }: PhoneBoardProps) {
  const rootRef = useRef<HTMLDivElement | null>(null)
  const index = useMemo(() => buildTaskIndex(tasks), [tasks])
  const columns = useMemo(
    () => buildBoardColumns(states, lists.find((list) => list.board === board.name), index, visible, null),
    [board.name, index, lists, states, visible],
  )
  const [columnIndex, setColumnIndex] = useState(() => initialColumn(columns))
  const [slide, setSlide] = useState<{ direction: 'left' | 'right'; seq: number } | null>(null)
  const [limits, setLimits] = useState<Record<string, number>>({})
  const swipeRef = useRef<{ x: number; y: number } | null>(null)
  const [entering, setEntering] = useState(true)

  useEffect(() => {
    const timer = window.setTimeout(() => setEntering(false), 1200)
    return () => window.clearTimeout(timer)
  }, [])

  const position = Math.min(columnIndex, Math.max(0, columns.length - 1))
  const column = columns[position] ?? null

  function goTo(next: number) {
    const clamped = Math.max(0, Math.min(columns.length - 1, next))
    if (clamped === position) return
    setSlide((current) => ({ direction: clamped > position ? 'left' : 'right', seq: (current?.seq ?? 0) + 1 }))
    setColumnIndex(clamped)
  }

  const { ui, actions } = useTaskInteractions({
    ...boardActions,
    rootRef,
    snapshot: tasks,
    onStateChanged: (state) => goTo(columns.findIndex((candidate) => candidate.state === state)),
  })
  const { openSheet, sheet } = usePhoneTaskSheet({ index, columns: states, boards, actions, onOpenDetail })

  const onPointerDown = (event: ReactPointerEvent) => {
    swipeRef.current = { x: event.clientX, y: event.clientY }
  }
  const onPointerUp = (event: ReactPointerEvent) => {
    const start = swipeRef.current
    swipeRef.current = null
    if (!start) return
    const dx = event.clientX - start.x
    const dy = event.clientY - start.y
    if (Math.abs(dx) > SWIPE_MIN_PX && Math.abs(dy) < SWIPE_MAX_DRIFT_PX) goTo(position + (dx < 0 ? 1 : -1))
  }

  const chips = (
    <div className="tmp-chips" role="tablist" aria-label="Estados">
      {columns.map((item, itemPosition) => (
        <button
          key={item.key}
          type="button"
          role="tab"
          data-state={item.key}
          aria-selected={itemPosition === position}
          className={`tmp-col-chip${itemPosition === position ? ' is-on' : ''}`}
          onClick={() => goTo(itemPosition)}
        >
          <span className="tmp-dot tmp-dot--state" />
          {item.label}
          <span className="tmp-col-chip-count">{item.count}</span>
        </button>
      ))}
    </div>
  )

  // The finished and cancelled columns are not where a task starts.
  const addState = column && !column.archived ? column.state : undefined
  const addHere = () => onNewTask({ board: board.name, state: addState })
  const limit = column?.archived ? limits[column.key] ?? CLOSED_PAGE : Infinity
  const shown = column?.tasks.slice(0, limit) ?? []

  return (
    <div ref={rootRef} className="tmp-screen">
      {renderHeader(chips)}
      <main className="tmp-main tmp-main--board" onPointerDown={onPointerDown} onPointerUp={onPointerUp} onPointerCancel={() => { swipeRef.current = null }}>
        {column ? (
          <section
            key={`${column.key}-${slide?.seq ?? 0}`}
            className={`tmp-column${slide ? ` is-in-${slide.direction}` : ''}`}
            aria-label={column.label}
            data-state={column.key}
          >
            <div className="tmp-stripe" />
            <div className="tmp-column-head">
              <button type="button" className="tmp-icon-btn tmp-column-nav" aria-label="Estado anterior" disabled={position === 0} onClick={() => goTo(position - 1)}>
                <PhoneIcon name="chevronLeft" size={15} strokeWidth={2.4} />
              </button>
              <h1 className="tmp-column-title">{column.label}</h1>
              <span className="tmp-count">{column.count}</span>
              <span className="tmp-grow" />
              <span className="tmp-column-pos">{position + 1} / {columns.length}</span>
              <button type="button" className="tmp-icon-btn tmp-column-nav" aria-label="Estado siguiente" disabled={position >= columns.length - 1} onClick={() => goTo(position + 1)}>
                <PhoneIcon name="chevronRight" size={15} strokeWidth={2.4} />
              </button>
            </div>
            <div className="tmp-column-body">
              {shown.map((task, taskPosition) => {
                const { done, total } = subtaskProgress(task, index.subtasksByParent.get(task.filePath) ?? NO_SUBTASKS)
                return (
                  <PhoneCard
                    key={task.filePath}
                    task={task}
                    done={done}
                    total={total}
                    showDescription
                    leaving={isLeaving(ui, task)}
                    flashSignal={flashSignalFor(task, ui, flashTaskId)}
                    entryDelayMs={entering ? 120 + Math.min(taskPosition, 10) * 70 : 0}
                    onOpenPriority={(item) => openSheet(item, 'prio')}
                    onOpenMenu={(item) => openSheet(item, 'task')}
                    onOpenDetail={(item) => onOpenDetail(item.filePath)}
                    onOpenWorkflow={actions.openWorkflow}
                    onStart={(item) => void actions.send({ kind: 'start-task', taskPath: item.filePath }).then((ok) => { if (ok) goTo(columns.findIndex((candidate) => candidate.key === 'in-progress')) })}
                    onPause={(item) => void actions.send({ kind: 'pause-task', taskPath: item.filePath }, item.filePath)}
                    onFinish={(item) => actions.leave(item, 'finish')}
                    onReopen={(item) => actions.changeState(item, 'Pendiente')}
                  />
                )
              })}
              {column.tasks.length > limit ? (
                <button type="button" className="tmp-add-row" onClick={() => setLimits((current) => ({ ...current, [column.key]: limit + CLOSED_PAGE }))}>
                  Ver {Math.min(CLOSED_PAGE, column.tasks.length - limit)} más
                </button>
              ) : null}
              {column.tasks.length === 0 ? (
                <div className="tmp-empty tmp-pop">
                  <strong>{visible ? 'Sin coincidencias' : `Nada en ${column.label}`}</strong>
                  <span>{visible ? 'Probá con otra palabra' : 'Una tarea llega acá cuando cambia de estado'}</span>
                </div>
              ) : null}
              {addState ? (
                <button type="button" className="tmp-add-row" onClick={addHere}>
                  <PhoneIcon name="plus" size={15} strokeWidth={2.2} />
                  Agregar en {column.label}
                </button>
              ) : null}
            </div>
          </section>
        ) : null}
        {columns.length > 1 ? <p className="tmp-hint">Deslizá de costado para cambiar de estado</p> : null}
      </main>
      <button type="button" className="tmp-fab" aria-label="Nueva tarea" onClick={addHere}>
        <PhoneIcon name="plus" size={24} strokeWidth={2.6} />
      </button>
      {sheet}
    </div>
  )
}
