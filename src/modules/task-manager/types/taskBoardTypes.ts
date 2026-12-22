/**
 * Board calendar, projects and planner views as the Rust backend
 * projects them (`backend-core/src/task_board_plan.rs`,
 * `task_planner.rs`, `task_management_view.rs`). The interface renders these
 * values; it never computes dates, slack or work order.
 */

/** When the numbers of the sprints go back to 1. */
export type SprintRestart = 'never' | 'year' | 'division'

/** A sprint the person knows; Rust counts the others from it. */
export interface SprintAnchor {
  /** `YYYY-MM-DD`. */
  date: string
  number: number
  restart: SprintRestart
}

/** Workday, sprints and divisions of a board (`TaskBoardPlanDto`). */
export interface TaskBoardPlan {
  /** Minutes since midnight, in steps of 30. */
  dayStartMinutes: number
  dayEndMinutes: number
  /** Monday first. */
  workDays: [boolean, boolean, boolean, boolean, boolean, boolean, boolean]
  sprintWeeks: number
  /** 0 is Monday, 4 is Friday. Only used without `sprintAnchor`. */
  sprintStartWeekday: number
  /** Null while the sprints are calculated from the start of the year. */
  sprintAnchor: SprintAnchor | null
  divisionsPerYear: number
  divisionPrefix: string
  yearStartMonth: number
}

export interface TaskBoardProject {
  name: string
  color: string
  taskCount: number
}

export interface TaskBoardCounts {
  /** Open root tasks (not finished or cancelled). */
  active: number
  inProgress: number
  pending: number
}

export interface TaskPaletteColor {
  name: string
  color: string
}

/** Names the color of a state (`data-state`). */
export type TaskStateKey = 'pending' | 'in-progress' | 'blocked' | 'completed' | 'cancelled'

/** A state of the tasks: the columns every board has, in order. */
export interface TaskStateColumn {
  state: 'Pendiente' | 'En progreso' | 'Bloqueada' | 'Finalizada' | 'Cancelada'
  key: TaskStateKey
  /** «Bloqueado», «Completado»…: what the interface shows. */
  label: string
  /** Finished and cancelled tasks. */
  archived: boolean
}

/** The tasks of a board, by path. Subtasks are listed by their task. */
export interface TaskBoardList {
  board: string
  /** Open tasks in the order the person gave them. */
  openPaths: string[]
  /** Finished and cancelled tasks, newest first. */
  closedPaths: string[]
}

// ---------------------------------------------------------------------------
// Edit board preview (`task_manager_board_plan_preview`)
// ---------------------------------------------------------------------------

export interface WorkdayPreset {
  label: string
  startMinutes: number
  endMinutes: number
  workDays?: TaskBoardPlan['workDays']
  active: boolean
}

export interface TaskBoardPlanPreview {
  summary: string
  workday: {
    title: string
    hint: string
    daysTitle: string
    startLabel: string
    endLabel: string
    hoursPerDay: string
    hoursPerWeek: string
    nowFraction: number
    presets: WorkdayPreset[]
  }
  sprints: {
    /** The sprint the person set, or the current one while they are calculated. */
    anchor: SprintAnchor
    automatic: boolean
    weeksLabel: string
    yearNote: string
    rows: Array<{
      number: number
      label: string
      range: string
      badgeKind: 'current' | 'next' | 'later' | 'next-year'
      badge: string
    }>
  }
  divisions: {
    unit: string
    yearLabel: string
    todayLabel: string
    sprintLabel: string
    bars: Array<{ label: string; days: number; current: boolean; tooltip: string }>
    sprintTicks: number[]
    todayFraction: number
    months: string[]
    duration: string
    sprintsPerDivision: string
    current: string
  }
}

// ---------------------------------------------------------------------------
// Completadas y Canceladas
// ---------------------------------------------------------------------------

/** One row of the finished or cancelled table, newest first. */
export interface TaskArchiveRow {
  /** Logical path, the identity of every intent. */
  taskPath: string
  /** Path the explorer shows, to open the ticket. */
  path: string
  title: string
  board: string
  boardColor: string | null
  priority: 'Baja' | 'Media' | 'Alta' | 'Urgente' | 'Atrasado'
  project: string | null
  /** «6 / 16 h»; null when there are no hours. */
  hoursLabel: string | null
  /** «12 oct – 25 oct»; null when there are no dates. */
  period: string | null
}

export interface TaskArchive {
  finished: TaskArchiveRow[]
  cancelled: TaskArchiveRow[]
}
