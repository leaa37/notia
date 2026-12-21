import { memo, type DragEvent as ReactDragEvent } from 'react'
import type { TaskStateColumn } from '../../types/taskBoardTypes'
import type { Board, TaskItem } from '../../types/taskManagerTypes'
import { useFlash, useNow } from '../card/cardHooks'
import { Icon } from '../card/icons'
import { assignedNames, isBlocked, isClosed, isRunning, plainTextPreview, subtaskProgress } from '../card/taskDisplay'
import { useTaskActions } from '../card/taskInteractions'
import {
  HoursField,
  PeopleField,
  PriorityChip,
  ProjectField,
  RunControls,
  StateButton,
  SubtaskToggle,
  TaskTitle,
  TimeField,
  UrgentButton,
  WorkflowChip,
} from '../card/TaskParts'
import type { PopKind } from '../card/taskViewTypes'

export interface TaskTableRowProps {
  task: TaskItem
  board: Board
  column: TaskStateColumn | null
  subtasks: TaskItem[]
  pop: PopKind | null
  /** Fixed menu open from this row. */
  menu: 'menu' | 'prio' | 'state' | null
  renaming: boolean
  expanded: boolean
  leaving: boolean
  dragging: boolean
  flashSignal: string | null
  /** A title sent with «Renombrar», shown until the backend answers. */
  pendingTitle: string | null
  entryDelayMs: number
  coarse: boolean
  onDragStart: (event: ReactDragEvent<HTMLElement>, path: string) => void
  onDragEnd: () => void
}

/** A task or a subtask as a row; its state, priority and hours change in place. */
export const TaskTableRow = memo(function TaskTableRow({
  task,
  board,
  column,
  subtasks,
  pop,
  menu,
  renaming,
  expanded,
  leaving,
  dragging,
  flashSignal,
  pendingTitle,
  entryDelayMs,
  coarse,
  onDragStart,
  onDragEnd,
}: TaskTableRowProps) {
  const actions = useTaskActions()
  const now = useNow(isRunning(task))
  const { ref, flashing } = useFlash<HTMLDivElement>(flashSignal)
  const { done, total } = subtaskProgress(task, subtasks)
  const isSubtask = Boolean(task.parentPath)
  const closed = isClosed(task)
  const blockNote = isBlocked(task) ? task.blockNote ?? '' : ''
  const description = blockNote ? '' : plainTextPreview(task.preview)
  const showProject = Boolean(task.project) || pop === 'project'
  const showPeople = assignedNames(task).length > 0 || pop === 'people'
  const showWorkflow = Boolean(task.workflow) && task.workflow?.status !== 'none'
  // Finished tasks are listed by date; a finished subtask keeps its place.
  const movable = !closed || isSubtask
  const classes = [
    'tm-lrow',
    isSubtask ? 'is-subtask' : '',
    closed ? 'is-closed' : '',
    pop ? 'is-raised' : '',
    flashing ? 'is-flash' : '',
    leaving ? 'is-leaving' : '',
    dragging ? 'is-dragging' : '',
  ].filter(Boolean).join(' ')

  return (
    <div
      ref={ref}
      className={classes}
      role="row"
      data-task-path={task.filePath}
      data-drag-path={movable ? task.filePath : undefined}
      draggable={movable && !pop && !menu && !renaming && !coarse && !leaving}
      onDragStart={(event) => onDragStart(event, task.filePath)}
      onDragEnd={onDragEnd}
      style={{ animationDelay: `${entryDelayMs}ms` }}
    >
      <span className="tm-grip" aria-hidden="true">
        {movable ? <Icon name="grip" size={14} /> : null}
      </span>
      <span className="tm-lcell-title" role="cell">
        <span className="tm-lcell-title-line">
          <TaskTitle task={task} title={pendingTitle ?? task.title} renaming={renaming} coarse={coarse} variant="list" />
          {isSubtask ? null : <SubtaskToggle task={task} done={done} total={total} expanded={expanded} variant="list" />}
        </span>
        {showProject || showPeople || showWorkflow || blockNote || description ? (
          <span className="tm-lmeta">
            <WorkflowChip task={task} />
            {showProject ? <ProjectField task={task} board={board} open={pop === 'project'} variant="list" /> : null}
            {showPeople ? <PeopleField task={task} board={board} open={pop === 'people'} variant="list" /> : null}
            {blockNote ? (
              <span className="tm-lblock">
                <Icon name="alert" size={12} strokeWidth={2.2} />
                <span className="tm-ellipsis">{blockNote}</span>
              </span>
            ) : description ? <span className="tm-ldesc tm-ellipsis">{description}</span> : null}
          </span>
        ) : null}
      </span>
      <span className="tm-lcell" role="cell">
        <StateButton task={task} column={column} now={now} expanded={menu === 'state'} />
      </span>
      <span className="tm-lcell" role="cell">
        <PriorityChip task={task} variant="list" expanded={menu === 'prio'} />
      </span>
      <span className="tm-lcell" role="cell"><HoursField task={task} kind="dedicated" now={now} /></span>
      <span className="tm-lcell" role="cell"><HoursField task={task} kind="estimated" now={now} /></span>
      <span className="tm-lcell" role="cell"><TimeField task={task} open={pop === 'time'} variant="list" now={now} /></span>
      <span className="tm-lactions" role="cell">
        {closed ? null : <UrgentButton task={task} />}
        <RunControls task={task} variant="list" />
        <button
          type="button"
          className="tm-icon-btn tm-icon-btn--bordered tm-lkebab"
          aria-label={isSubtask ? 'Opciones de la subtarea' : 'Opciones de la tarea'}
          aria-haspopup="menu"
          aria-expanded={menu === 'menu'}
          onClick={(event) => actions.toggleMenu(task, 'menu', event.currentTarget, 'end')}
        >
          <Icon name="kebab" size={14} />
        </button>
      </span>
    </div>
  )
})
