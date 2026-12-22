import { describe, expect, it } from 'vitest'
import type { TaskArchiveRow } from '../types/taskBoardTypes'
import type { TaskItem } from '../types/taskManagerTypes'
import { archiveBoards, filterTasks, hasTaskFilters, NO_TASK_FILTERS } from './taskFilters'

function task(fileName: string, extra: Partial<TaskItem> = {}): TaskItem {
  return {
    filePath: `task-mannager/equipo/${fileName}.md`,
    path: `task-mannager/equipo/${fileName}.md`,
    fileName,
    title: fileName,
    detail: '',
    state: 'Pendiente',
    startDate: '',
    endDate: '',
    dynamicEndDate: true,
    board: 'Equipo',
    priority: 'Media',
    dedicatedHours: 0,
    estimatedHours: 0,
    deviationHours: 0,
    parentPath: null,
    order: 1,
    preview: '',
    ...extra,
  }
}

const TASKS = [
  task('Pagos', { priority: 'Alta', preview: 'Integrar el proveedor' }),
  task('Sandbox', { parentPath: 'task-mannager/equipo/Pagos.md' }),
  task('Contratos', { detail: 'Corresponsalías del exterior', state: 'En progreso' }),
  task('Informe', { parentPath: 'task-mannager/equipo/Contratos.md', priority: 'Baja' }),
]

const names = (tasks: TaskItem[]) => tasks.map((item) => item.fileName)

describe('task filters', () => {
  it('keep everything without filters', () => {
    expect(hasTaskFilters(NO_TASK_FILTERS)).toBe(false)
    expect(filterTasks(TASKS, NO_TASK_FILTERS)).toBe(TASKS)
  })

  it('find words of the title and the detail, without accents', () => {
    expect(names(filterTasks(TASKS, { ...NO_TASK_FILTERS, query: 'proveedor' }))).toEqual(['Pagos', 'Sandbox'])
    expect(names(filterTasks(TASKS, { ...NO_TASK_FILTERS, query: 'corresponsalias' }))).toEqual(['Contratos', 'Informe'])
  })

  it('filter by state, priority and board', () => {
    expect(names(filterTasks(TASKS, { ...NO_TASK_FILTERS, state: 'En progreso' }))).toEqual(['Contratos', 'Informe'])
    expect(names(filterTasks(TASKS, { ...NO_TASK_FILTERS, priority: 'Alta' }))).toEqual(['Pagos', 'Sandbox'])
    expect(filterTasks(TASKS, { ...NO_TASK_FILTERS, board: 'otro' })).toEqual([])
    expect(filterTasks(TASKS, { ...NO_TASK_FILTERS, board: 'equipo' })).toHaveLength(4)
  })

  it('keep the parent of a subtask that matches', () => {
    // «Informe» is Baja and its parent is not: the parent stays to hold it.
    expect(names(filterTasks(TASKS, { ...NO_TASK_FILTERS, priority: 'Baja' }))).toEqual(['Contratos', 'Informe'])
    expect(names(filterTasks(TASKS, { ...NO_TASK_FILTERS, query: 'sandbox' }))).toEqual(['Pagos', 'Sandbox'])
  })

  it('offer each board of the finished rows once, in order', () => {
    const row = (board: string) => ({ board }) as TaskArchiveRow
    expect(archiveBoards([row('Viajes'), row('casa'), row(' viajes ')])).toEqual(['casa', 'Viajes'])
  })
})
