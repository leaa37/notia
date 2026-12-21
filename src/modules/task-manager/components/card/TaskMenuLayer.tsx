import type { TaskStateColumn } from '../../types/taskBoardTypes'
import type { Board } from '../../types/taskManagerTypes'
import { BlockNotePopover } from './BlockNotePopover'
import { PriorityPicker } from './PriorityPicker'
import { TaskMenu } from './TaskMenu'
import type { TaskIndex } from './taskDisplay'
import type { TaskUiState } from './taskInteractions'

interface TaskMenuLayerProps {
  ui: TaskUiState
  index: TaskIndex
  columns: TaskStateColumn[]
  boards: Board[]
}

/** The fixed menu of the view, whichever is open: ⋯, Estado, Tablero, Prioridad or Motivo del bloqueo. */
export function TaskMenuLayer({ ui, index, columns, boards }: TaskMenuLayerProps) {
  const menu = ui.menu
  const task = menu ? index.taskByPath.get(menu.path) : undefined
  if (!menu || !task) return null
  if (menu.view === 'prio') return <PriorityPicker task={task} menu={menu} />
  if (menu.view === 'block-note') return <BlockNotePopover task={task} menu={menu} />
  return <TaskMenu task={task} menu={menu} columns={columns} boards={boards} expanded={ui.expanded.has(task.filePath)} />
}
