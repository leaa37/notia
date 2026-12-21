import type { TaskBoardList, TaskStateColumn } from './types/taskBoardTypes'
import type { Board, TaskItem } from './types/taskManagerTypes'

/** Boards, columns and tasks as the backend sends them, for the tests of the module. */

export const COLUMNS: TaskStateColumn[] = [
  { state: 'Pendiente', key: 'pending', label: 'Pendiente', archived: false },
  { state: 'En progreso', key: 'in-progress', label: 'En progreso', archived: false },
  { state: 'Bloqueada', key: 'blocked', label: 'Bloqueado', archived: false },
  { state: 'Finalizada', key: 'completed', label: 'Completado', archived: true },
  { state: 'Cancelada', key: 'cancelled', label: 'Cancelado', archived: true },
]

export function makeBoard(name: string, overrides: Partial<Board> = {}): Board {
  return {
    name,
    color: '#6C8EFF',
    activityHoursPerDay: 9,
    plan: {
      dayStartMinutes: 540,
      dayEndMinutes: 1080,
      workDays: [true, true, true, true, true, false, false],
      sprintWeeks: 2,
      sprintStartWeekday: 0,
      divisionsPerYear: 4,
      divisionPrefix: 'Q',
      yearStartMonth: 1,
    },
    members: [],
    projects: [],
    counts: { active: 0, inProgress: 0, pending: 0 },
    nextMemberColor: '#A78BFA',
    nextProjectColor: '#D9B44A',
    ...overrides,
  }
}

export const taskPath = (name: string, board = 'default') => `tm/${board}/${name}.md`

export function makeTask(name: string, overrides: Partial<TaskItem> = {}): TaskItem {
  const path = taskPath(name, overrides.board)
  return {
    id: `id-${name}`,
    filePath: path,
    path,
    fileName: name,
    title: name,
    detail: '',
    state: 'Pendiente',
    startDate: '',
    endDate: '',
    dynamicEndDate: false,
    board: 'default',
    priority: 'Media',
    dedicatedHours: 0,
    estimatedHours: 0,
    deviationHours: 0,
    parentPath: null,
    order: 0,
    preview: '',
    ...overrides,
  }
}

/** The lists the backend would send for these tasks: open and closed roots, by board. */
export function listsOf(tasks: TaskItem[], boards: Board[]): TaskBoardList[] {
  const isClosed = (task: TaskItem) => task.state === 'Finalizada' || task.state === 'Cancelada'
  return boards.map((board) => {
    const roots = tasks.filter((task) => task.board === board.name && !task.parentPath)
    return {
      board: board.name,
      openPaths: roots.filter((task) => !isClosed(task)).map((task) => task.filePath),
      closedPaths: roots.filter(isClosed).map((task) => task.filePath),
    }
  })
}
