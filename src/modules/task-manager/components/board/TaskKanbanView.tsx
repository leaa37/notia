import { Fragment, useEffect, useMemo, useRef, useState } from 'react'
import type { Board, TaskItem, TaskState } from '../../types/taskManagerTypes'
import '../../styles/taskManagerTokens.css'
import '../../styles/taskCard.css'
import '../../styles/taskBoard.css'
import { useCoarsePointer } from '../card/cardHooks'
import { Icon } from '../card/icons'
import { TaskCard } from '../card/TaskCard'
import { buildBoardColumns, buildTaskIndex, placementOrder, type BoardColumnModel, type PendingPlacement } from '../card/taskDisplay'
import { flashSignalFor, isLeaving, TaskActionsContext, useTaskInteractions } from '../card/taskInteractions'
import { TaskMenuLayer } from '../card/TaskMenuLayer'
import type { TaskBoardActions, TaskViewData } from '../card/taskViewTypes'
import { useTaskDrag, type DropTarget } from '../card/useTaskDrag'

export type { TaskBoardActions } from '../card/taskViewTypes'

export interface TaskKanbanViewProps extends TaskViewData, TaskBoardActions {
  board: Board
  showDescriptions: boolean
  /** Columns folded by the person, by state key; the empty ones fold by default. */
  collapsed: Record<string, boolean>
  onToggleCollapsed: (columnKey: string, collapsed: boolean) => void
}

/** Entry animations play while the view appears, not on every reload. */
const ENTRY_WINDOW_MS = 1200
/** Finished and cancelled tasks a column shows before «Ver más». */
const CLOSED_PAGE = 20
const NO_SUBTASKS: TaskItem[] = []

/** Tablero: a column per state, with drag and drop between and inside them. */
export function TaskKanbanView({
  board,
  boards,
  columns,
  lists,
  tasks,
  visible,
  showDescriptions,
  collapsed,
  onToggleCollapsed,
  flashTaskId,
  onNewTask,
  ...boardActions
}: TaskKanbanViewProps) {
  const rootRef = useRef<HTMLDivElement | null>(null)
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const coarse = useCoarsePointer()
  const [pending, setPending] = useState<PendingPlacement | null>(null)
  const [entering, setEntering] = useState(true)
  const [closedLimit, setClosedLimit] = useState(CLOSED_PAGE)
  const index = useMemo(() => buildTaskIndex(tasks), [tasks])
  const list = lists.find((candidate) => candidate.board === board.name)
  const model = useMemo(() => buildBoardColumns(columns, list, index, visible, pending), [columns, index, list, pending, visible])

  useEffect(() => {
    const timer = window.setTimeout(() => setEntering(false), ENTRY_WINDOW_MS)
    return () => window.clearTimeout(timer)
  }, [])

  const isCollapsed = (column: BoardColumnModel) => collapsed[column.key] ?? column.count === 0
  const openColumn = (state: TaskState) => {
    const column = model.find((candidate) => candidate.state === state)
    if (column && isCollapsed(column)) onToggleCollapsed(column.key, false)
  }

  const { ui, actions, noteDragEnd } = useTaskInteractions({ ...boardActions, rootRef, snapshot: tasks, onStateChanged: openColumn })

  const {
    draggingPath,
    target: dropTarget,
    touchDragging,
    ghostLabel,
    attachGhost,
    onCardDragStart,
    onCardDragEnd,
    columnHandlers,
    rootHandlers,
  } = useTaskDrag({
    rootRef,
    scrollRef,
    canDrag: (path) => (
      ui.pop?.path !== path && ui.menu?.path !== path && ui.renaming !== path && !ui.expanded.has(path) && !ui.leaving.has(path)
    ),
    labelOf: (path) => index.taskByPath.get(path)?.title ?? '',
    onGestureEnd: noteDragEnd,
    onDrop: (path: string, target: DropTarget) => {
      const column = model.find((candidate) => candidate.key === target.column)
      const task = index.taskByPath.get(path)
      if (!column || !task) return
      const changesState = task.state !== column.state
      // The finished ones are listed by date: they have no place to choose.
      if (column.archived && !changesState) return
      const wasCollapsed = isCollapsed(column)
      if (wasCollapsed) onToggleCollapsed(column.key, false)
      const place = column.archived ? 0 : wasCollapsed ? Number.MAX_SAFE_INTEGER : target.index
      const orderedPaths = placementOrder(column.tasks.map((item) => item.filePath), path, place)
      if (!orderedPaths) return
      const placement: PendingPlacement = { taskPath: path, column: column.key, orderedPaths }
      setPending(placement)
      void actions.send({ kind: 'place-task', taskPath: path, orderedPaths, ...(changesState ? { state: column.state } : {}) }).then((ok) => {
        setPending((current) => (current === placement ? null : current))
        if (ok) actions.flashTask(path)
      })
    },
  })

  const draggedState = draggingPath ? index.taskByPath.get(draggingPath)?.state : undefined

  return (
    <TaskActionsContext.Provider value={actions}>
      <div
        ref={rootRef}
        className={`tm-kanban${coarse ? ' tm-coarse' : ''}${touchDragging ? ' is-touch-dragging' : ''}`}
        {...rootHandlers}
      >
        <div ref={scrollRef} className="tm-board-scroll tm-scroll" data-tm-scroll>
          {model.map((column, columnIndex) => {
            const animationDelay = entering ? `${columnIndex * 70}ms` : '0ms'
            const isDropTarget = dropTarget?.column === column.key && draggedState !== column.state
            const dropClass = isDropTarget ? ' is-drop' : ''
            if (isCollapsed(column)) {
              return (
                <section
                  key={column.key}
                  className={`tm-col is-collapsed${dropClass}`}
                  data-drop-group={column.key}
                  data-state={column.key}
                  aria-label={`${column.label}, plegada`}
                  style={{ animationDelay }}
                  {...columnHandlers}
                >
                  <div className="tm-stripe" style={{ animationDelay }} />
                  <button
                    type="button"
                    className="tm-icon-btn tm-col-btn"
                    aria-label={`Expandir ${column.label}`}
                    onClick={() => onToggleCollapsed(column.key, false)}
                  >
                    <Icon name="chevronsRight" size={14} />
                  </button>
                  <span className="tm-col-vertical">{column.label}</span>
                  <span className="tm-count-pill is-muted">{column.count}</span>
                </section>
              )
            }
            const draggedIndex = draggingPath ? column.tasks.findIndex((task) => task.filePath === draggingPath) : -1
            const slotIndex = !column.archived && dropTarget?.column === column.key && dropTarget.index !== draggedIndex ? dropTarget.index : null
            const shown = column.archived ? column.tasks.slice(0, closedLimit) : column.tasks
            const hidden = column.tasks.length - shown.length
            const newTask = () => onNewTask({ board: board.name, state: column.state })
            let otherIndex = 0
            return (
              <section
                key={column.key}
                className={`tm-col${dropClass}`}
                data-drop-group={column.key}
                data-state={column.key}
                aria-label={column.label}
                style={{ animationDelay }}
                {...columnHandlers}
              >
                <div className="tm-col-head-wrap">
                  <div className="tm-stripe" style={{ animationDelay }} />
                  <div className="tm-col-head">
                    <h2 className="tm-col-title">{column.label}</h2>
                    <span className="tm-count-pill">{column.count}</span>
                    <span className="tm-grow" />
                    {column.archived ? null : (
                      <button type="button" className="tm-icon-btn tm-col-btn" aria-label={`Agregar tarea en ${column.label}`} onClick={newTask}>
                        <Icon name="plus" size={15} />
                      </button>
                    )}
                    <button
                      type="button"
                      className="tm-icon-btn tm-col-btn"
                      aria-label={`Plegar ${column.label}`}
                      onClick={() => onToggleCollapsed(column.key, true)}
                    >
                      <Icon name="chevronsLeft" size={14} />
                    </button>
                  </div>
                </div>
                <div className="tm-col-body">
                  {shown.map((task, taskIndex) => {
                    const path = task.filePath
                    const isDragged = path === draggingPath
                    const slotBefore = !isDragged && slotIndex === otherIndex
                    if (!isDragged) otherIndex += 1
                    return (
                      <Fragment key={path}>
                        {slotBefore ? <div className="tm-drop-slot" aria-hidden="true" /> : null}
                        <TaskCard
                          task={task}
                          board={board}
                          subtasks={index.subtasksByParent.get(path) ?? NO_SUBTASKS}
                          showDescriptions={showDescriptions}
                          pop={ui.pop?.path === path ? ui.pop.kind : null}
                          menu={ui.menu?.path === path ? (ui.menu.view === 'prio' ? 'prio' : 'menu') : null}
                          renaming={ui.renaming === path}
                          expanded={ui.expanded.has(path)}
                          leaving={isLeaving(ui, task)}
                          dragging={isDragged}
                          flashSignal={flashSignalFor(task, ui, flashTaskId)}
                          pendingTitle={ui.titles.get(path) ?? null}
                          entryDelayMs={entering ? columnIndex * 70 + 160 + taskIndex * 60 : 0}
                          coarse={coarse}
                          onDragStart={onCardDragStart}
                          onDragEnd={onCardDragEnd}
                        />
                      </Fragment>
                    )
                  })}
                  {slotIndex !== null && slotIndex >= otherIndex ? <div className="tm-drop-slot" aria-hidden="true" /> : null}
                  {column.tasks.length === 0 ? (
                    <div className="tm-col-empty tm-pop-in">{visible ? 'Sin coincidencias' : 'Soltá una tarea acá'}</div>
                  ) : null}
                  {hidden > 0 ? (
                    <button type="button" className="tm-col-add" onClick={() => setClosedLimit((limit) => limit + CLOSED_PAGE)}>
                      <Icon name="chevronDown" size={14} />
                      Ver {Math.min(hidden, CLOSED_PAGE)} más de {hidden}
                    </button>
                  ) : null}
                  {column.archived ? null : (
                    <button type="button" className="tm-col-add" onClick={newTask}>
                      <Icon name="plus" size={14} />
                      Agregar tarea
                    </button>
                  )}
                </div>
              </section>
            )
          })}
        </div>
        <TaskMenuLayer ui={ui} index={index} columns={columns} boards={boards} />
        {ghostLabel ? (
          <div ref={attachGhost} className="tm-drag-ghost" aria-hidden="true">
            <span>{ghostLabel}</span>
          </div>
        ) : null}
      </div>
    </TaskActionsContext.Provider>
  )
}
