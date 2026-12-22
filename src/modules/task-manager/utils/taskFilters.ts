import type { TaskArchiveRow } from '../types/taskBoardTypes'
import type { TaskItem, TaskPriority, TaskState } from '../types/taskManagerTypes'

/*
 * Filters of the board and the lists. They only choose which tickets the
 * view shows: the tickets, their order and every change stay with Rust.
 */

export interface TaskFilters {
  /** Words of the title, the detail or the step of the workflow. */
  query: string
  state: TaskState | ''
  priority: TaskPriority | ''
  /** Board, in the Tabla, Completadas and Canceladas. */
  board: string
}

export const NO_TASK_FILTERS: TaskFilters = { query: '', state: '', priority: '', board: '' }

export function hasTaskFilters(filters: TaskFilters): boolean {
  return Boolean(filters.query.trim() || filters.state || filters.priority || filters.board)
}

/** Text compared without case or accents. */
function folded(value: string): string {
  return value.normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase().trim()
}

/** The values of the tickets, once each (ignoring case), in alphabetical order. */
function distinct(values: Iterable<string>): string[] {
  const byKey = new Map<string, string>()
  for (const value of values) {
    const trimmed = value.trim()
    if (trimmed && !byKey.has(folded(trimmed))) byKey.set(folded(trimmed), trimmed)
  }
  return [...byKey.values()].sort((left, right) => left.localeCompare(right, 'es'))
}

function matches(task: TaskItem, filters: TaskFilters): boolean {
  if (filters.state && task.state !== filters.state) return false
  if (filters.priority && task.priority !== filters.priority) return false
  if (filters.board && folded(task.board) !== folded(filters.board)) return false
  const words = folded(filters.query).split(/\s+/).filter(Boolean)
  if (words.length === 0) return true
  const text = folded([task.title, task.preview, task.detail, task.workflow?.step ?? ''].join(' '))
  return words.every((word) => text.includes(word))
}

/**
 * The tickets the filters keep. A ticket stays when it matches or when one
 * of its subtasks does; the subtasks of a ticket that stays stay with it.
 */
export function filterTasks(tasks: readonly TaskItem[], filters: TaskFilters): TaskItem[] {
  if (!hasTaskFilters(filters)) return tasks as TaskItem[]
  const kept = new Set<string>()
  for (const task of tasks) {
    if (matches(task, filters)) kept.add(task.parentPath ?? task.filePath)
  }
  return tasks.filter((task) => kept.has(task.parentPath ?? task.filePath))
}

/** The boards of the finished or cancelled rows, for their filter. */
export function archiveBoards(rows: readonly TaskArchiveRow[]): string[] {
  return distinct(rows.map((row) => row.board))
}

/** The finished or cancelled rows the search and filters keep. */
export function filterArchiveRows(rows: readonly TaskArchiveRow[], filters: TaskFilters): TaskArchiveRow[] {
  if (!hasTaskFilters(filters)) return rows as TaskArchiveRow[]
  const words = folded(filters.query).split(/\s+/).filter(Boolean)
  return rows.filter((row) => {
    if (filters.priority && row.priority !== filters.priority) return false
    if (filters.board && folded(row.board) !== folded(filters.board)) return false
    const text = folded([row.title, row.board].join(' '))
    return words.every((word) => text.includes(word))
  })
}

/** Quick filters of the phone's «Tabla». */
export type QuickFilter = 'all' | 'progress' | 'urgent'

/** Whether a task passes a quick filter. */
export function matchesQuickFilter(task: TaskItem, filter: QuickFilter): boolean {
  switch (filter) {
    case 'all': return true
    case 'progress': return task.state === 'En progreso'
    case 'urgent': return task.priority === 'Atrasado' || task.priority === 'Urgente' || task.priority === 'Alta'
  }
}
