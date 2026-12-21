import type { TaskBoardExecuteResult, TaskBoardIntent } from '../../services/taskManagerService'
import type { TaskBoardList, TaskStateColumn } from '../../types/taskBoardTypes'
import type { Board, NewTaskPreset, TaskItem } from '../../types/taskManagerTypes'

/** What the table and the board ask of the shell. */
export interface TaskBoardActions {
  /** Sends an intent; resolves with the backend answer, rejects with an Error whose message the parent already shows. */
  onIntent: (intent: TaskBoardIntent) => Promise<TaskBoardExecuteResult>
  onOpenTask: (task: TaskItem) => void
  onEditSource: (task: TaskItem) => void
  onComment: (task: TaskItem) => void
  /** The workflow of a task: its diagram and what can be done. */
  onOpenWorkflow: (task: TaskItem) => void
  /** People and projects of the board of the task. */
  onOpenPeoplePanel: (tab: 'people' | 'projects', board: string) => void
}

/** What the table and the board draw. */
export interface TaskViewData {
  boards: Board[]
  columns: TaskStateColumn[]
  lists: TaskBoardList[]
  tasks: TaskItem[]
  /** Tasks the search and the filters keep; null keeps every one. */
  visible: ReadonlySet<string> | null
  /** Task the shell highlights after an action. */
  flashTaskId: string | null
  onNewTask: (preset: NewTaskPreset) => void
}

export type PopKind = 'project' | 'people' | 'time'
export type MenuView = 'menu' | 'state' | 'board' | 'prio' | 'block-note'
export type LeaveKind = 'finish' | 'cancel' | 'delete'

/** Where a fixed menu hangs from, in viewport coordinates. */
export interface MenuAnchor {
  top: number
  bottom: number
  left: number
  right: number
}

export interface MenuState {
  path: string
  view: MenuView
  /** The menu opened on this view, not from «⋯»: there is nothing to go back to. */
  direct: boolean
  anchor: MenuAnchor
  /** `end` aligns the menu's right edge with the trigger (kebab); `start` its left edge (chip). */
  align: 'start' | 'end'
  trigger: HTMLElement | null
}
