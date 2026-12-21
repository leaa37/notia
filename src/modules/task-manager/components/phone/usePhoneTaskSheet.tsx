import { useState, type ReactNode } from 'react'
import type { TaskStateColumn } from '../../types/taskBoardTypes'
import type { Board, TaskItem, TaskState } from '../../types/taskManagerTypes'
import type { TaskIndex } from '../card/taskDisplay'
import type { TaskCardActions } from '../card/taskInteractions'
import { PhoneTaskSheet, type PhoneTaskSheetView } from './PhoneTaskSheet'

interface PhoneTaskSheetOptions {
  index: TaskIndex
  columns: TaskStateColumn[]
  boards: Board[]
  actions: TaskCardActions
  onOpenDetail: (taskPath: string) => void
}

/** To the column of a state: the archived ones leave with their animation. */
export function changePhoneState(actions: TaskCardActions, task: TaskItem, state: TaskState) {
  if (task.state === state) return
  if (state === 'Finalizada') actions.leave(task, 'finish')
  else if (state === 'Cancelada') actions.leave(task, 'cancel')
  else actions.changeState(task, state)
}

/** The sheet with the options of a task, shared by the Tabla and the Tablero of the phone. */
export function usePhoneTaskSheet({ index, columns, boards, actions, onOpenDetail }: PhoneTaskSheetOptions): {
  openSheet: (task: TaskItem, view: PhoneTaskSheetView) => void
  sheet: ReactNode
} {
  const [open, setOpen] = useState<{ path: string; view: PhoneTaskSheetView; fromTask: boolean } | null>(null)
  const task = open ? index.taskByPath.get(open.path) : undefined
  const close = () => setOpen(null)
  const then = (action: () => void) => () => {
    close()
    action()
  }
  const openSheet = (target: TaskItem, view: PhoneTaskSheetView) => setOpen({ path: target.filePath, view, fromTask: false })
  if (!open || !task) return { openSheet, sheet: null }
  const taskPath = task.filePath
  const send = (kind: 'start-task' | 'pause-task' | 'unblock-task' | 'mark-urgent' | 'duplicate-task') => then(() => {
    void actions.send({ kind, taskPath }, taskPath).then((ok) => { if (ok && kind === 'mark-urgent') actions.flashTask(taskPath) })
  })
  return {
    openSheet,
    sheet: (
      <PhoneTaskSheet
        task={task}
        view={open.view}
        fromTask={open.fromTask}
        columns={columns}
        boards={boards}
        onView={(view) => setOpen({ path: taskPath, view, fromTask: true })}
        onClose={close}
        onStart={send('start-task')}
        onPause={send('pause-task')}
        onUnblock={send('unblock-task')}
        onUrgent={send('mark-urgent')}
        onDuplicate={send('duplicate-task')}
        onState={(state) => then(() => changePhoneState(actions, task, state))()}
        onBoard={(board) => then(() => actions.moveToBoard(task, board))()}
        onPriority={(priority) => then(() => {
          void actions.send({ kind: 'change-priority', taskPath, priority }, taskPath).then((ok) => { if (ok) actions.flashTask(taskPath) })
        })()}
        onOpenDetail={then(() => onOpenDetail(taskPath))}
        onOpenWorkflow={then(() => actions.openWorkflow(task))}
        onDelete={then(() => actions.leave(task, 'delete'))}
      />
    ),
  }
}
