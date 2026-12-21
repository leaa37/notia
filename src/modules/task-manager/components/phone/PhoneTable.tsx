import { useMemo, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import type { TaskStateColumn } from '../../types/taskBoardTypes'
import type { Board, TaskItem } from '../../types/taskManagerTypes'
import { matchesQuickFilter, type QuickFilter } from '../../utils/taskFilters'
import { useNow } from '../card/cardHooks'
import {
  buildTableGroups,
  buildTaskIndex,
  formatElapsed,
  formatHourNumber,
  isBlocked,
  isClosed,
  isRunning,
  liveDedicatedHours,
  priorityLabel,
  priorityTone,
  stateColumnOf,
  subtaskProgress,
  summarizeTime,
} from '../card/taskDisplay'
import { flashSignalFor, isLeaving, useTaskInteractions } from '../card/taskInteractions'
import type { TaskBoardActions, TaskViewData } from '../card/taskViewTypes'
import { KebabIcon, PhoneIcon } from './phoneIcons'
import { PersonStack, TimeRing } from './phoneParts'
import { usePhoneTaskSheet } from './usePhoneTaskSheet'

export interface PhoneTableProps extends TaskViewData, TaskBoardActions {
  collapsed: Record<string, boolean>
  onToggleCollapsed: (board: string, collapsed: boolean) => void
  renderHeader: (filters: ReactNode) => ReactNode
  /** Board a new task starts on. */
  newTaskBoard: string
  onOpenDetail: (taskPath: string) => void
}

const FILTERS: Array<{ id: QuickFilter; label: string }> = [
  { id: 'all', label: 'Todas' },
  { id: 'mine', label: 'Mías' },
  { id: 'progress', label: 'En progreso' },
  { id: 'urgent', label: 'Urgentes y altas' },
]
const CLOSED_SHOWN = 3
const CLOSED_PAGE = 20
const NO_SUBTASKS: TaskItem[] = []

/** Hours still to do in some rows: estimate minus dedicated, never below zero. */
function remainingHours(rows: TaskItem[]): number {
  return rows.reduce((sum, task) => sum + Math.max(0, task.estimatedHours - Math.max(0, task.dedicatedHours)), 0)
}

function meOf(board: Board | undefined): string | null {
  return board?.members.find((member) => member.isMe)?.name ?? null
}

/** The Tabla on a phone: every board as a foldable group of rows. */
export function PhoneTable({
  boards,
  columns,
  lists,
  tasks,
  visible,
  flashTaskId,
  onNewTask,
  collapsed,
  onToggleCollapsed,
  renderHeader,
  newTaskBoard,
  onOpenDetail,
  ...boardActions
}: PhoneTableProps) {
  const rootRef = useRef<HTMLDivElement | null>(null)
  const [filter, setFilter] = useState<QuickFilter>('all')
  const [closedLimits, setClosedLimits] = useState<Record<string, number>>({})
  const index = useMemo(() => buildTaskIndex(tasks), [tasks])
  const groups = useMemo(() => buildTableGroups(lists, index, visible, null), [index, lists, visible])
  const { ui, actions } = useTaskInteractions({ ...boardActions, rootRef, snapshot: tasks })
  const { openSheet, sheet } = usePhoneTaskSheet({ index, columns, boards, actions, onOpenDetail })
  const passes = (task: TaskItem, by: QuickFilter) => matchesQuickFilter(task, by, meOf(boards.find((board) => board.name === task.board)))
  const filtered = filter !== 'all' || visible !== null

  const filterChips = (
    <div className="tmp-chips" role="group" aria-label="Filtro rápido">
      {FILTERS.map((item) => (
        <button
          key={item.id}
          type="button"
          aria-pressed={filter === item.id}
          className={`tmp-filter-chip${filter === item.id ? ' is-on' : ''}`}
          onClick={() => setFilter(item.id)}
        >
          {item.label}
          <span className="tmp-filter-count">{groups.reduce((sum, group) => sum + group.open.filter((task) => passes(task, item.id)).length, 0)}</span>
        </button>
      ))}
    </div>
  )

  return (
    <div ref={rootRef} className="tmp-screen">
      {renderHeader(filterChips)}
      <main className="tmp-main tmp-main--list">
        {groups.map((group, position) => {
          const board = boards.find((candidate) => candidate.name === group.board)
          if (!board) return null
          const open = group.open.filter((task) => passes(task, filter))
          // A quick filter is about the work to do: only the search looks among the finished ones.
          const allClosed = filter === 'all' ? group.closed : []
          const closed = allClosed.slice(0, closedLimits[board.name] ?? CLOSED_SHOWN)
          const hidden = allClosed.length - closed.length
          if (filtered && open.length + allClosed.length === 0) return null
          const isOpen = filtered || !collapsed[board.name]
          const hours = remainingHours(open)
          const row = (task: TaskItem, rowPosition: number) => (
            <PhoneTableRow
              key={task.filePath}
              task={task}
              column={stateColumnOf(columns, task.state)}
              subtasks={index.subtasksByParent.get(task.filePath) ?? NO_SUBTASKS}
              leaving={isLeaving(ui, task)}
              flash={flashSignalFor(task, ui, flashTaskId) !== null}
              delayMs={Math.min(rowPosition, 10) * 40}
              onCheck={() => (isClosed(task) ? actions.changeState(task, 'Pendiente') : actions.leave(task, 'finish'))}
              onOpen={() => onOpenDetail(task.filePath)}
              onState={() => openSheet(task, 'state')}
              onMenu={() => openSheet(task, 'task')}
              onWorkflow={() => actions.openWorkflow(task)}
            />
          )
          return (
            <section
              key={board.name}
              className="tmp-list-group"
              aria-label={board.name}
              style={{ '--tm-state': board.color, animationDelay: `${position * 50}ms` } as CSSProperties}
            >
              <div className="tmp-stripe" />
              <button type="button" className="tmp-list-head" aria-expanded={isOpen} disabled={filtered} onClick={() => onToggleCollapsed(board.name, isOpen)}>
                <PhoneIcon name="chevronRight" size={15} strokeWidth={2.4} className={`tmp-list-chevron${isOpen ? ' is-open' : ''}`} />
                <span className="tmp-list-name">{board.name}</span>
                <span className="tmp-count">{open.length}</span>
                <span className="tmp-grow" />
                {hours > 0 ? <span className="tmp-list-hours">{formatHourNumber(hours)} h restantes</span> : null}
              </button>
              {isOpen ? (
                <div className="tmp-list-rows">
                  {open.map(row)}
                  {group.count === 0 ? <div className="tmp-list-empty">Todavía no hay tareas en este tablero.</div> : null}
                  {closed.map(row)}
                  {hidden > 0 ? (
                    <button
                      type="button"
                      className="tmp-list-more"
                      onClick={() => setClosedLimits((current) => ({ ...current, [board.name]: closed.length + CLOSED_PAGE }))}
                    >
                      Ver {Math.min(hidden, CLOSED_PAGE)} terminadas más
                    </button>
                  ) : null}
                  {filtered ? null : (
                    <button type="button" className="tmp-list-more tmp-list-more--add" onClick={() => onNewTask({ board: board.name })}>
                      <PhoneIcon name="plus" size={14} strokeWidth={2.2} />
                      Agregar en {board.name}
                    </button>
                  )}
                </div>
              ) : null}
            </section>
          )
        })}
        {filtered && groups.every((group) => !group.open.some((task) => passes(task, filter)) && (filter !== 'all' || group.closed.length === 0)) ? (
          <div className="tmp-empty"><strong>Nada coincide con el filtro</strong></div>
        ) : null}
      </main>
      <button type="button" className="tmp-fab" aria-label="Nueva tarea" onClick={() => onNewTask({ board: newTaskBoard })}>
        <PhoneIcon name="plus" size={24} strokeWidth={2.6} />
      </button>
      {sheet}
    </div>
  )
}

interface PhoneTableRowProps {
  task: TaskItem
  column: TaskStateColumn | null
  subtasks: TaskItem[]
  leaving: boolean
  flash: boolean
  delayMs: number
  /** Finish the task, or reopen a finished one. */
  onCheck: () => void
  onOpen: () => void
  onState: () => void
  onMenu: () => void
  onWorkflow: () => void
}

function PhoneTableRow({ task, column, subtasks, leaving, flash, delayMs, onCheck, onOpen, onState, onMenu, onWorkflow }: PhoneTableRowProps) {
  const running = isRunning(task)
  const blocked = isBlocked(task)
  const closed = isClosed(task)
  const now = useNow(running)
  const time = summarizeTime(liveDedicatedHours(task, now), task.estimatedHours)
  const { done, total } = subtaskProgress(task, subtasks)
  const tone = priorityTone(task.priority)
  const people = task.people ?? []
  const checked = leaving || task.state === 'Finalizada'
  const classes = ['tmp-list-row', leaving ? 'is-done' : '', closed ? 'is-closed' : '', flash ? 'is-flash' : ''].filter(Boolean).join(' ')
  return (
    <div className={classes} data-task-path={task.filePath} style={{ animationDelay: `${delayMs}ms` }}>
      <button
        type="button"
        className={`tmp-check${running ? ' is-running' : ''}${blocked ? ' is-blocked' : ''}${checked ? ' is-checked' : ''}`}
        aria-label={`${closed ? 'Reabrir' : 'Finalizar'} ${task.title}`}
        onClick={onCheck}
      >
        {checked ? <PhoneIcon name="check" size={14} strokeWidth={3.4} className="tmp-check-mark" /> : null}
        {!checked && closed ? <PhoneIcon name="close" size={12} strokeWidth={3} /> : null}
        {!checked && running ? <span className="tmp-pulse-dot" /> : null}
        {!checked && blocked ? <PhoneIcon name="lock" size={12} strokeWidth={2.6} /> : null}
      </button>
      <span className="tmp-list-body">
        <button type="button" className="tmp-list-title tmp-clamp2" onClick={onOpen}>{task.title}</button>
        <span className="tmp-list-meta">
          <button type="button" className="tmp-state-chip" data-state={column?.key} aria-label={`Estado ${column?.label ?? task.state}. Cambiar`} onClick={onState}>
            {running ? formatElapsed(task, now) || column?.label : column?.label}
          </button>
          <span className={`tmp-list-prio tmp-prio--${tone}`}><span className="tmp-prio-dot" />{priorityLabel(task.priority)}</span>
          {total > 0 ? <span className="tmp-tabular">☰ {done}/{total}</span> : null}
          {people.length ? <PersonStack people={people} size={20} /> : null}
          {task.project ? (
            <span className="tmp-list-project"><span className="tmp-square tmp-square--sm" style={{ background: task.projectColor ?? 'var(--tm-muted)' }} />{task.project}</span>
          ) : null}
          {task.workflow && !closed ? (
            <button type="button" className="tmp-list-workflow" aria-label={`Workflow ${task.workflow.name}: ${task.workflow.step}`} onClick={onWorkflow}>
              <PhoneIcon name="workflow" size={13} />
              <span>{task.workflow.step || task.workflow.name}</span>
            </button>
          ) : null}
        </span>
      </span>
      <TimeRing time={time} size={26} label={false} />
      <button type="button" className="tmp-icon-btn tmp-card-kebab" aria-label={`Opciones de ${task.title}`} onClick={onMenu}>
        <KebabIcon />
      </button>
    </div>
  )
}
