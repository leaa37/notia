import { Fragment, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import type { Board, TaskItem } from '../../types/taskManagerTypes'
import '../../styles/taskManagerTokens.css'
import '../../styles/taskCard.css'
import '../../styles/taskTable.css'
import { useCoarsePointer } from '../card/cardHooks'
import { Icon } from '../card/icons'
import { SubtaskAddField } from '../card/SubtasksPanel'
import { buildTableGroups, buildTaskIndex, inOrder, placementOrder, stateColumnOf, type PendingPlacement, type TableGroupModel } from '../card/taskDisplay'
import { flashSignalFor, isLeaving, TaskActionsContext, useTaskInteractions } from '../card/taskInteractions'
import { TaskMenuLayer } from '../card/TaskMenuLayer'
import type { TaskBoardActions, TaskViewData } from '../card/taskViewTypes'
import { useTaskDrag, type DropTarget } from '../card/useTaskDrag'
import { BoardMenu, type BoardMenuEntry, type BoardMenuState } from './BoardMenu'
import { TaskTableRow } from './TaskTableRow'

export interface TaskTableViewProps extends TaskViewData, TaskBoardActions {
  /** Boards folded by the person, by name. */
  collapsed: Record<string, boolean>
  onToggleCollapsed: (board: string, collapsed: boolean) => void
  /** Create, edit, sort and delete boards (never on a published one). */
  canManageBoards: boolean
  onOpenBoard: (board: string) => void
  onNewBoard: () => void
  onEditBoard: (board: Board) => void
  onDeleteBoard: (board: Board) => void
}

const ENTRY_WINDOW_MS = 1200
/** Finished and cancelled tasks a board shows, and how many more each «Ver más» brings. */
const CLOSED_SHOWN = 3
const CLOSED_PAGE = 20
const NO_SUBTASKS: TaskItem[] = []
const HEADERS = ['', 'Tarea', 'Estado', 'Prioridad', 'Dedicado', 'Estimado', '%', 'Acciones']

/** List of the boards themselves, for dragging them. */
const BOARDS_LIST = 'boards'
const boardKey = (name: string) => `board:${name}`
const subtasksKey = (parentPath: string) => `subtasks:${parentPath}`

/** Tabla: every board as a foldable group, a row per task and its subtasks under it. */
export function TaskTableView({
  boards,
  columns,
  lists,
  tasks,
  visible,
  flashTaskId,
  onNewTask,
  collapsed,
  onToggleCollapsed,
  canManageBoards,
  onOpenBoard,
  onNewBoard,
  onEditBoard,
  onDeleteBoard,
  ...boardActions
}: TaskTableViewProps) {
  const rootRef = useRef<HTMLDivElement | null>(null)
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const coarse = useCoarsePointer()
  const [pending, setPending] = useState<PendingPlacement | null>(null)
  const [entering, setEntering] = useState(true)
  const [closedLimits, setClosedLimits] = useState<Record<string, number>>({})
  const [boardMenu, setBoardMenu] = useState<BoardMenuState | null>(null)
  const index = useMemo(() => buildTaskIndex(tasks), [tasks])
  const groups = useMemo(() => buildTableGroups(lists, index, visible, pending), [index, lists, pending, visible])
  // While searching only the boards with matches show, and they show open.
  const shownGroups = visible ? groups.filter((group) => group.open.length + group.closed.length > 0) : groups

  useEffect(() => {
    const timer = window.setTimeout(() => setEntering(false), ENTRY_WINDOW_MS)
    return () => window.clearTimeout(timer)
  }, [])

  const openGroup = (board: string) => {
    if (collapsed[board]) onToggleCollapsed(board, false)
  }

  const { ui, actions, noteDragEnd } = useTaskInteractions({ ...boardActions, rootRef, snapshot: tasks, onBoardChanged: openGroup })

  const place = (placement: PendingPlacement) => {
    setPending(placement)
    void actions.send({ kind: 'place-task', taskPath: placement.taskPath, orderedPaths: placement.orderedPaths }).then((ok) => {
      setPending((current) => (current === placement ? null : current))
      if (ok) actions.flashTask(placement.taskPath)
    })
  }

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
    canDrag: (path) => {
      if (path.startsWith('board:')) return canManageBoards && !visible
      return ui.pop?.path !== path && ui.menu?.path !== path && ui.renaming !== path && !ui.leaving.has(path)
    },
    accepts: (path, column) => {
      if (path.startsWith('board:')) return column === BOARDS_LIST
      const parentPath = index.taskByPath.get(path)?.parentPath
      return parentPath ? column === subtasksKey(parentPath) : column.startsWith('board:')
    },
    labelOf: (path) => index.taskByPath.get(path)?.title ?? path.replace(/^board:/, ''),
    onGestureEnd: noteDragEnd,
    onDrop: (path: string, target: DropTarget) => {
      if (target.column === BOARDS_LIST) {
        const names = placementOrder(groups.map((group) => group.board), path.replace(/^board:/, ''), target.index)
        if (names) void actions.send({ kind: 'reorder-boards', names })
        return
      }
      const task = index.taskByPath.get(path)
      if (!task) return
      if (task.parentPath) {
        const subtasks = index.subtasksByParent.get(task.parentPath) ?? NO_SUBTASKS
        const orderedPaths = placementOrder(subtasks.map((subtask) => subtask.filePath), path, target.index)
        if (orderedPaths) place({ taskPath: path, column: target.column, orderedPaths })
        return
      }
      const group = groups.find((candidate) => boardKey(candidate.board) === target.column)
      if (!group) return
      if (group.board !== task.board) {
        openGroup(group.board)
        actions.moveToBoard(task, group.board)
        return
      }
      const orderedPaths = placementOrder(group.open.map((open) => open.filePath), path, target.index)
      if (orderedPaths) place({ taskPath: path, column: group.board, orderedPaths })
    },
  })

  const slotFor = (key: string, paths: string[]): number | null => {
    if (dropTarget?.column !== key) return null
    return dropTarget.index === paths.indexOf(draggingPath ?? '') ? null : dropTarget.index
  }

  const row = (task: TaskItem, board: Board, entryDelayMs: number) => {
    const path = task.filePath
    const menuView = ui.menu?.path === path ? ui.menu.view : null
    return (
      <TaskTableRow
        task={task}
        board={board}
        column={stateColumnOf(columns, task.state)}
        subtasks={index.subtasksByParent.get(path) ?? NO_SUBTASKS}
        pop={ui.pop?.path === path ? ui.pop.kind : null}
        menu={menuView === null ? null : ui.menu?.direct && (menuView === 'prio' || menuView === 'state') ? menuView : 'menu'}
        renaming={ui.renaming === path}
        expanded={ui.expanded.has(path)}
        leaving={isLeaving(ui, task)}
        dragging={path === draggingPath}
        flashSignal={flashSignalFor(task, ui, flashTaskId)}
        pendingTitle={ui.titles.get(path) ?? null}
        entryDelayMs={entryDelayMs}
        coarse={coarse}
        onDragStart={onCardDragStart}
        onDragEnd={onCardDragEnd}
      />
    )
  }

  /** Rows of a list with the slot where the dragged one would go. */
  const rows = (key: string, items: TaskItem[], render: (task: TaskItem, position: number) => ReactNode) => {
    const slot = slotFor(key, items.map((task) => task.filePath))
    let otherIndex = 0
    const nodes = items.map((task, position) => {
      const isDragged = task.filePath === draggingPath
      const slotBefore = !isDragged && slot === otherIndex
      if (!isDragged) otherIndex += 1
      return (
        <Fragment key={task.filePath}>
          {slotBefore ? <div className="tm-lslot" aria-hidden="true" /> : null}
          {render(task, position)}
        </Fragment>
      )
    })
    return (
      <>
        {nodes}
        {slot !== null && slot >= otherIndex ? <div className="tm-lslot" aria-hidden="true" /> : null}
      </>
    )
  }

  const taskWithSubtasks = (task: TaskItem, board: Board, entryDelayMs: number) => {
    const key = subtasksKey(task.filePath)
    const subtasks = index.subtasksByParent.get(task.filePath) ?? NO_SUBTASKS
    return (
      <>
        {row(task, board, entryDelayMs)}
        {ui.expanded.has(task.filePath) ? (
          <div className="tm-lsubs" role="rowgroup" aria-label={`Subtareas de ${task.title}`} data-drop-group={key} {...columnHandlers}>
            {rows(key, pending?.column === key ? inOrder(subtasks, pending.orderedPaths) : subtasks, (subtask) => row(subtask, board, 0))}
            <SubtaskAddField parent={task} label={`Agregar subtarea a ${task.title}`} />
          </div>
        ) : null}
      </>
    )
  }

  const closeBoardMenu = (restoreFocus: boolean) => {
    const trigger = boardMenu?.trigger
    setBoardMenu(null)
    if (restoreFocus && trigger?.isConnected) trigger.focus()
  }

  const toggleBoardMenu = (board: string, trigger: HTMLElement) => {
    if (boardMenu?.board === board) {
      setBoardMenu(null)
      return
    }
    const rect = trigger.getBoundingClientRect()
    actions.closeMenu(false)
    setBoardMenu({ board, trigger, anchor: { top: rect.top, bottom: rect.bottom, left: rect.left, right: rect.right } })
  }

  const boardMenuEntries = (board: Board): BoardMenuEntry[] => {
    const position = groups.findIndex((group) => group.board === board.name)
    const move = (direction: 'up' | 'down') => () => void actions.send({ kind: 'move-board', name: board.name, direction })
    return [
      { id: 'open', label: 'Abrir tablero', icon: 'board', run: () => onOpenBoard(board.name) },
      { id: 'people', label: 'Personas y proyectos', icon: 'people', run: () => boardActions.onOpenPeoplePanel('people', board.name) },
      ...(canManageBoards ? [
        { id: 'edit', label: 'Editar tablero', icon: 'pencil', run: () => onEditBoard(board) },
        { id: 'up', label: 'Subir', icon: 'arrowUp', disabled: position <= 0, run: move('up') },
        { id: 'down', label: 'Bajar', icon: 'arrowDown', disabled: position >= groups.length - 1, run: move('down') },
        { id: 'delete', label: 'Eliminar tablero', icon: 'trash', danger: true, disabled: board.name === 'default', run: () => onDeleteBoard(board) },
      ] satisfies BoardMenuEntry[] : []),
    ]
  }

  const group = (model: TableGroupModel, position: number) => {
    const board = boards.find((candidate) => candidate.name === model.board)
    if (!board) return null
    const open = visible !== null || !collapsed[board.name]
    const key = boardKey(board.name)
    const delay = entering ? position * 50 : 0
    const isDropTarget = dropTarget?.column === key && index.taskByPath.get(draggingPath ?? '')?.board !== board.name
    const boardsSlot = slotFor(BOARDS_LIST, groups.map((candidate) => boardKey(candidate.board)))
    const draggedBoard = groups.findIndex((candidate) => boardKey(candidate.board) === draggingPath)
    // The slot counts the boards without the dragged one.
    const slotBefore = boardsSlot !== null && draggedBoard !== position && boardsSlot === (draggedBoard >= 0 && draggedBoard < position ? position - 1 : position)
    const closedLimit = closedLimits[board.name] ?? (visible ? CLOSED_PAGE : CLOSED_SHOWN)
    const closed = model.closed.slice(0, closedLimit)
    const hidden = model.closed.length - closed.length
    const shownCount = visible ? model.open.length + model.closed.length : model.open.length
    return (
      <Fragment key={board.name}>
        {slotBefore ? <div className="tm-lslot" aria-hidden="true" /> : null}
        <section
          className={`tm-lgroup${isDropTarget ? ' is-drop' : ''}${draggingPath === key ? ' is-dragging' : ''}`}
          data-drop-group={key}
          aria-label={board.name}
          style={{ animationDelay: `${delay}ms` }}
          {...columnHandlers}
        >
          <div
            className="tm-lgroup-head"
            data-drag-path={canManageBoards ? key : undefined}
            data-drag-list={BOARDS_LIST}
            draggable={canManageBoards && !coarse && visible === null}
            onDragStart={(event) => onCardDragStart(event, key)}
            onDragEnd={onCardDragEnd}
          >
            <button
              type="button"
              className={`tm-lgroup-toggle${open ? ' is-open' : ''}`}
              data-drag-ok
              aria-label={`${open ? 'Plegar' : 'Expandir'} ${board.name}`}
              aria-expanded={open}
              disabled={visible !== null}
              onClick={() => onToggleCollapsed(board.name, open)}
            >
              <Icon name="chevronRight" size={14} strokeWidth={2.2} className="tm-chev-rot" />
              <span className="tm-dot" style={board.color ? ({ '--tm-dot': board.color } as CSSProperties) : undefined} />
              <span className="tm-col-title">{board.name}</span>
              <span className="tm-count-pill">{shownCount}</span>
            </button>
            <span className="tm-grow" />
            <button type="button" className="tm-lgroup-add" aria-label={`Nueva tarea en ${board.name}`} onClick={() => onNewTask({ board: board.name })}>
              <Icon name="plus" size={14} />
              Nueva tarea
            </button>
            <button
              type="button"
              className="tm-icon-btn tm-col-btn"
              aria-label={`Opciones de ${board.name}`}
              aria-haspopup="menu"
              aria-expanded={boardMenu?.board === board.name}
              onClick={(event) => toggleBoardMenu(board.name, event.currentTarget)}
            >
              <Icon name="kebab" size={15} />
            </button>
          </div>
          {open ? (
            <div className="tm-lgroup-body" role="rowgroup">
              {rows(isDropTarget ? '' : key, model.open, (task, taskIndex) => (
                taskWithSubtasks(task, board, entering ? delay + 90 + Math.min(taskIndex, 12) * 35 : 0)
              ))}
              {model.count === 0 ? <div className="tm-lempty">Todavía no hay tareas en este tablero.</div> : null}
              {closed.map((task) => <Fragment key={task.filePath}>{taskWithSubtasks(task, board, 0)}</Fragment>)}
              {hidden > 0 ? (
                <button
                  type="button"
                  className="tm-lmore"
                  onClick={() => setClosedLimits((current) => ({ ...current, [board.name]: closedLimit + CLOSED_PAGE }))}
                >
                  <Icon name="chevronDown" size={13} strokeWidth={2.2} />
                  Ver {Math.min(hidden, CLOSED_PAGE)} terminadas más{hidden > CLOSED_PAGE ? ` de ${hidden}` : ''}
                </button>
              ) : null}
            </div>
          ) : null}
        </section>
      </Fragment>
    )
  }

  const boardsSlotAtEnd = dropTarget?.column === BOARDS_LIST && dropTarget.index >= groups.length - 1
    && draggingPath !== boardKey(groups[groups.length - 1]?.board ?? '')
  const menuBoard = boardMenu ? boards.find((board) => board.name === boardMenu.board) : undefined

  return (
    <TaskActionsContext.Provider value={actions}>
      <div
        ref={rootRef}
        className={`tm-list${coarse ? ' tm-coarse' : ''}${touchDragging ? ' is-touch-dragging' : ''}`}
        {...rootHandlers}
      >
        <div ref={scrollRef} className="tm-list-scroll tm-scroll" data-tm-scroll>
          <div className="tm-list-inner" role="table" aria-label="Tareas por tablero" data-drop-group={BOARDS_LIST} {...columnHandlers}>
            <div className="tm-lhead" role="row">
              {HEADERS.map((label) => <span key={label} role="columnheader">{label}</span>)}
            </div>
            {shownGroups.map(group)}
            {boardsSlotAtEnd ? <div className="tm-lslot" aria-hidden="true" /> : null}
            {visible && shownGroups.length === 0 ? <div className="tm-lempty tm-lempty--alone">Sin coincidencias</div> : null}
            {canManageBoards && !visible ? (
              <button type="button" className="tm-lnew-board" onClick={onNewBoard}>
                <Icon name="plus" size={15} />
                Nuevo tablero
              </button>
            ) : null}
          </div>
        </div>
        <TaskMenuLayer ui={ui} index={index} columns={columns} boards={boards} />
        {boardMenu && menuBoard ? <BoardMenu menu={boardMenu} entries={boardMenuEntries(menuBoard)} onClose={closeBoardMenu} /> : null}
        {ghostLabel ? (
          <div ref={attachGhost} className="tm-drag-ghost" aria-hidden="true">
            <span>{ghostLabel}</span>
          </div>
        ) : null}
      </div>
    </TaskActionsContext.Provider>
  )
}
