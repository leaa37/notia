import type { TaskBoardList, TaskStateColumn, TaskStateKey } from '../../types/taskBoardTypes'
import type { TaskItem, TaskPriority, TaskState } from '../../types/taskManagerTypes'

/*
 * What the table and the board show of the tasks the backend projects: the
 * rows and columns of its lists, the running clock and the labels of the
 * time ring. Presentation only; Rust decides every result.
 */

/** The card leaves (finish, cancel, delete) in this time before the intent goes. */
export const LEAVE_MS = 320
export const FLASH_MS = 1000
/** Length of the r=11 ring of the time circle. */
export const RING_CIRCUMFERENCE = 69.12
const HOUR_MS = 3_600_000

export type PriorityTone = 'overdue' | 'urgent' | 'high' | 'medium' | 'low' | 'none'

export interface PriorityOption {
  name: TaskPriority
  description: string
  key: string
  tone: PriorityTone
}

/** In the order of the picker; keys 1–5. */
export const PRIORITY_OPTIONS: readonly PriorityOption[] = [
  { name: 'Atrasado', description: 'Ya se pasó de su fecha', key: '1', tone: 'overdue' },
  { name: 'Urgente', description: 'Requiere atención inmediata', key: '2', tone: 'urgent' },
  { name: 'Alta', description: 'Va primero en la fila', key: '3', tone: 'high' },
  { name: 'Media', description: 'Ritmo normal', key: '4', tone: 'medium' },
  { name: 'Baja', description: 'Cuando haya tiempo', key: '5', tone: 'low' },
]

export function priorityTone(priority: TaskPriority | ''): PriorityTone {
  return PRIORITY_OPTIONS.find((option) => option.name === priority)?.tone ?? 'none'
}

export function priorityLabel(priority: TaskPriority | ''): string {
  return priority || 'Sin prioridad'
}

export function isRunning(task: TaskItem): boolean {
  return task.state === 'En progreso'
}

export function isBlocked(task: TaskItem): boolean {
  return task.state === 'Bloqueada'
}

export function isPending(task: TaskItem): boolean {
  return task.state === 'Pendiente'
}

/** Finished or cancelled. */
export function isClosed(task: TaskItem): boolean {
  return task.state === 'Finalizada' || task.state === 'Cancelada'
}

/** Names the color of a state, where the columns are not at hand. */
export const STATE_KEYS: Record<TaskStateColumn['state'], TaskStateKey> = {
  Pendiente: 'pending',
  'En progreso': 'in-progress',
  Bloqueada: 'blocked',
  Finalizada: 'completed',
  Cancelada: 'cancelled',
}

/** Dedicated hours with the running time folded in. */
export function liveDedicatedHours(task: TaskItem, nowMs: number): number {
  const base = task.dedicatedHours > 0 ? task.dedicatedHours : 0
  if (!isRunning(task) || !task.startedAtUnixMs) return base
  return base + Math.max(0, nowMs - task.startedAtUnixMs) / HOUR_MS
}

/** «6», «1,5»: one decimal, comma. */
export function formatHourNumber(hours: number): string {
  return (Math.round(hours * 10) / 10).toString().replace('.', ',')
}

export function formatHours(hours: number): string {
  return `${formatHourNumber(hours)} h`
}

/** «m:ss» since the task started running; empty when it is not running. */
export function formatElapsed(task: TaskItem, nowMs: number): string {
  if (!isRunning(task) || !task.startedAtUnixMs) return ''
  const seconds = Math.max(0, Math.floor((nowMs - task.startedAtUnixMs) / 1000))
  const rest = seconds % 60
  return `${Math.floor(seconds / 60)}:${rest < 10 ? '0' : ''}${rest}`
}

/** A step of the time popover: never below zero, two decimals. */
export function stepHours(value: number, delta: number): number {
  return Math.max(0, Math.round((value + delta) * 100) / 100)
}

export interface TimeSummary {
  spent: number
  estimate: number
  hasEstimate: boolean
  over: boolean
  /** Spent over estimate, 0 without an estimate. */
  ratio: number
  /** Ring offset of the fill circle. */
  ringOffset: number
  ringVisible: boolean
  percentText: string
  longLabel: string
  spentLabel: string
  estimateLabel: string
  spentShort: string
  estimateShort: string
  barPercent: number
  aria: string
}

export function summarizeTime(spent: number, estimateHours: number): TimeSummary {
  const estimate = estimateHours > 0 ? estimateHours : 0
  const hasEstimate = estimate > 0
  const ratio = hasEstimate ? spent / estimate : 0
  const over = hasEstimate && spent > estimate + 0.0001
  const percent = Math.round(ratio * 100)
  return {
    spent,
    estimate,
    hasEstimate,
    over,
    ratio,
    ringOffset: hasEstimate ? RING_CIRCUMFERENCE * (1 - Math.min(1, ratio)) : RING_CIRCUMFERENCE,
    ringVisible: hasEstimate && spent > 0,
    percentText: hasEstimate ? String(percent) : '–',
    longLabel: hasEstimate ? (over ? `+${formatHours(spent - estimate)} excedido` : `${percent}% del estimado`) : 'Sin estimar',
    spentLabel: formatHours(spent),
    estimateLabel: hasEstimate ? formatHours(estimate) : 'sin estimar',
    spentShort: formatHourNumber(spent),
    estimateShort: hasEstimate ? `${formatHourNumber(estimate)} h` : '—',
    barPercent: Math.min(100, ratio * 100),
    aria: hasEstimate
      ? `Tiempo: ${formatHours(spent)} dedicadas de ${formatHours(estimate)} estimadas. Editar`
      : `Sin estimación (${formatHours(spent)} dedicadas). Estimar`,
  }
}

/** The Markdown excerpt of a ticket as plain text for a 2-line clamp. */
export function plainTextPreview(markdown: string): string {
  return markdown
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/<[^>]+>/g, ' ')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[\[([^\]|]+)\|([^\]]+)\]\]/g, '$2')
    .replace(/\[\[([^\]]+)\]\]/g, '$1')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^\s{0,3}(?:-{3,}|\*{3,}|_{3,})\s*$/gm, ' ')
    .replace(/^\s{0,3}(?:#{1,6}|>+|[-*+](?:\s+\[[ xX]\])?|\d+[.)])\s+/gm, '')
    .replace(/(\*\*|__|~~|`)/g, '')
    .replace(/(^|[\s(])[*_]([^*_\s][^*_]*)[*_](?=[\s).,;:!?]|$)/g, '$1$2')
    .replace(/\s+/g, ' ')
    .trim()
}

/** People assigned to a task, by name. */
export function assignedNames(task: TaskItem): string[] {
  if (task.people?.length) return task.people.map((person) => person.name)
  return task.assignees ?? []
}

/** The tasks a view can show, by path, and the subtasks of each one. */
export interface TaskIndex {
  taskByPath: ReadonlyMap<string, TaskItem>
  /** Without the cancelled ones, in their order. */
  subtasksByParent: ReadonlyMap<string, TaskItem[]>
}

export function buildTaskIndex(tasks: readonly TaskItem[]): TaskIndex {
  const taskByPath = new Map(tasks.map((task) => [task.filePath, task]))
  const subtasksByParent = new Map<string, TaskItem[]>()
  for (const task of tasks) {
    const subtasks = (task.subtaskPaths ?? []).flatMap((path) => taskByPath.get(path) ?? []).filter((subtask) => subtask.state !== 'Cancelada')
    if (subtasks.length) subtasksByParent.set(task.filePath, subtasks)
  }
  return { taskByPath, subtasksByParent }
}

/** A drop sent to the backend, shown in place until it answers. */
export interface PendingPlacement {
  taskPath: string
  /** Column or board it was dropped on. */
  column: string
  orderedPaths: string[]
}

export interface BoardColumnModel extends TaskStateColumn {
  /** Every task of the board in this state, filtered or not. */
  count: number
  /** The tasks the filters keep: in their order, the finished ones newest first. */
  tasks: TaskItem[]
}

/** The columns of a board: one per state, with the tasks of `list` in it. */
export function buildBoardColumns(
  columns: readonly TaskStateColumn[],
  list: TaskBoardList | undefined,
  index: TaskIndex,
  /** Paths the filters keep; null keeps every task. */
  visible: ReadonlySet<string> | null,
  pending: PendingPlacement | null,
): BoardColumnModel[] {
  const tasks = [...(list?.openPaths ?? []), ...(list?.closedPaths ?? [])].flatMap((path) => index.taskByPath.get(path) ?? [])
  const keyOf = (task: TaskItem) => (
    pending?.taskPath === task.filePath ? pending.column : columns.find((column) => column.state === task.state)?.key
  )
  return columns.map((column) => {
    const inColumn = tasks.filter((task) => keyOf(task) === column.key)
    const shown = visible ? inColumn.filter((task) => visible.has(task.filePath)) : inColumn
    return {
      ...column,
      count: inColumn.length,
      tasks: pending?.column === column.key ? inOrder(shown, pending.orderedPaths) : shown,
    }
  })
}

/** Tasks in the order of `paths`; the others keep their place at the end. */
export function inOrder(tasks: TaskItem[], paths: string[]): TaskItem[] {
  const place = new Map(paths.map((path, index) => [path, index]))
  const placeOf = (task: TaskItem) => place.get(task.filePath) ?? paths.length
  return [...tasks].sort((left, right) => placeOf(left) - placeOf(right))
}

export interface TableGroupModel {
  /** Name of the board. */
  board: string
  open: TaskItem[]
  /** Finished and cancelled, newest first. */
  closed: TaskItem[]
  /** Every task of the board, filtered or not. */
  count: number
}

/** The Tabla: the tasks of each board, open first. */
export function buildTableGroups(
  lists: readonly TaskBoardList[],
  index: TaskIndex,
  visible: ReadonlySet<string> | null,
  pending: PendingPlacement | null,
): TableGroupModel[] {
  const tasksOf = (paths: string[]) => paths
    .flatMap((path) => index.taskByPath.get(path) ?? [])
    .filter((task) => !visible || visible.has(task.filePath))
  return lists.map((list) => {
    const open = tasksOf(list.openPaths)
    return {
      board: list.board,
      open: pending?.column === list.board ? inOrder(open, pending.orderedPaths) : open,
      closed: tasksOf(list.closedPaths),
      count: list.openPaths.length + list.closedPaths.length,
    }
  })
}

/** Done and total subtasks: the backend's counts, or the listed ones. */
export function subtaskProgress(task: TaskItem, subtasks: readonly TaskItem[]): { done: number; total: number } {
  if (typeof task.subtaskTotal === 'number') {
    return { done: task.subtaskDone ?? 0, total: task.subtaskTotal }
  }
  return { done: subtasks.filter((subtask) => subtask.state === 'Finalizada').length, total: subtasks.length }
}

/** The shown list after a drop at `index` among the others; null when nothing moves. */
export function placementOrder(shown: readonly string[], dragged: string, index: number): string[] | null {
  const ordered = shown.filter((item) => item !== dragged)
  ordered.splice(Math.min(Math.max(0, index), ordered.length), 0, dragged)
  const unchanged = shown.length === ordered.length && shown.every((item, position) => item === ordered[position])
  return unchanged ? null : ordered
}

/** The state of a task as the interface names it. */
export function stateColumnOf(columns: readonly TaskStateColumn[], state: TaskState): TaskStateColumn | null {
  return columns.find((column) => column.state === state) ?? null
}

export function prefersReducedMotion(): boolean {
  return typeof window !== 'undefined'
    && typeof window.matchMedia === 'function'
    && window.matchMedia('(prefers-reduced-motion: reduce)').matches
}
