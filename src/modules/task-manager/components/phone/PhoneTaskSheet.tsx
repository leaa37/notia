import type { ReactNode } from 'react'
import type { TaskStateColumn } from '../../types/taskBoardTypes'
import type { Board, TaskItem, TaskPriority, TaskState } from '../../types/taskManagerTypes'
import { useNow } from '../card/cardHooks'
import { assignedNames, formatHourNumber, isBlocked, isClosed, isPending, isRunning, liveDedicatedHours, PRIORITY_OPTIONS, priorityLabel, priorityTone, stateColumnOf, summarizeTime } from '../card/taskDisplay'
import { PhoneSheet, PhoneSheetTitle } from './PhoneSheet'
import { PauseIcon, PhoneIcon, PlayIcon, type PhoneIconName } from './phoneIcons'

export type PhoneTaskSheetView = 'task' | 'state' | 'prio' | 'board'

interface PhoneTaskSheetProps {
  task: TaskItem
  view: PhoneTaskSheetView
  /** The sheet opened on this view from the task's options: «Volver» goes back. */
  fromTask: boolean
  columns: TaskStateColumn[]
  boards: Board[]
  onView: (view: PhoneTaskSheetView) => void
  onClose: () => void
  onStart: () => void
  onPause: () => void
  onUnblock: () => void
  onUrgent: () => void
  onState: (state: TaskState) => void
  onPriority: (priority: TaskPriority) => void
  onBoard: (board: string) => void
  onOpenDetail: () => void
  onOpenWorkflow: () => void
  onDuplicate: () => void
  onDelete: () => void
}

const VIEW_LABEL: Record<PhoneTaskSheetView, string> = {
  task: 'Opciones de la tarea',
  state: 'Estado',
  prio: 'Prioridad',
  board: 'Mover a otro tablero',
}

function Chevron() {
  return <PhoneIcon name="chevronRight" size={14} strokeWidth={2.4} className="tmp-row-chevron" />
}

/** Options of a task and what they open: its state, its priority and its board. */
export function PhoneTaskSheet(props: PhoneTaskSheetProps) {
  const { task, view, fromTask, onView, onClose } = props
  const back = fromTask ? () => onView('task') : undefined
  return (
    <PhoneSheet label={VIEW_LABEL[view]} onClose={onClose}>
      {view === 'task' ? <TaskOptions {...props} /> : <PhoneSheetTitle title={VIEW_LABEL[view]} onBack={back} />}
      {view === 'state' ? <StateChoices columns={props.columns} current={task.state} onPick={props.onState} /> : null}
      {view === 'prio' ? <PriorityChoices current={task.priority} onPick={props.onPriority} /> : null}
      {view === 'board' ? <BoardChoices boards={props.boards} current={task.board} onPick={props.onBoard} /> : null}
    </PhoneSheet>
  )
}

function Choices<T extends string>({ label, options, current, onPick }: {
  label: string
  options: Array<{ value: T; label: string; mark: ReactNode; hint?: string }>
  current: T | ''
  onPick: (value: T) => void
}) {
  return (
    <div className="tmp-group" role="radiogroup" aria-label={label}>
      {options.map((option) => {
        const checked = option.value === current
        return (
          <button key={option.value} type="button" role="radio" aria-checked={checked} className={`tmp-row${checked ? ' is-current' : ''}`} onClick={() => onPick(option.value)}>
            {option.mark}
            <span className="tmp-row-label">{option.label}</span>
            {option.hint ? <span className="tmp-row-value">{option.hint}</span> : null}
            {checked ? <PhoneIcon name="check" size={17} strokeWidth={2.6} className="tmp-tick" /> : null}
          </button>
        )
      })}
    </div>
  )
}

/** The states as radio rows, also for the detail screen. */
export function StateChoices({ columns, current, onPick }: { columns: TaskStateColumn[]; current: TaskState; onPick: (state: TaskState) => void }) {
  return (
    <Choices<TaskState>
      label="Estado"
      current={current}
      options={columns.map((column) => ({ value: column.state, label: column.label, mark: <span className="tmp-square tmp-square--state" data-state={column.key} /> }))}
      onPick={onPick}
    />
  )
}

export function BoardChoices({ boards, current, onPick }: { boards: Board[]; current: string; onPick: (board: string) => void }) {
  return (
    <Choices
      label="Tableros"
      current={current}
      options={boards.map((board) => ({
        value: board.name,
        label: board.name,
        mark: <span className="tmp-square" style={{ background: board.color }} />,
        hint: String(board.counts.active),
      }))}
      onPick={onPick}
    />
  )
}

/** The priorities as large radio rows, also for the detail screen. */
export function PriorityChoices({ current, onPick }: { current: TaskPriority | ''; onPick: (priority: TaskPriority) => void }) {
  return (
    <div className="tmp-prio-list" role="radiogroup" aria-label="Prioridad">
      {PRIORITY_OPTIONS.map((option) => {
        const checked = option.name === current
        return (
          <button
            key={option.name}
            type="button"
            role="radio"
            aria-checked={checked}
            className={`tmp-prio-option tmp-prio--${option.tone}${checked ? ' is-current' : ''}`}
            onClick={() => onPick(option.name)}
          >
            <span className="tmp-prio-option-dot" />
            <span className="tmp-row-text">
              <span className="tmp-prio-option-name">{option.name}</span>
              <span className="tmp-row-sub">{option.description}</span>
            </span>
            {checked ? <PhoneIcon name="check" size={18} strokeWidth={2.6} className="tmp-tick" /> : null}
          </button>
        )
      })}
    </div>
  )
}

function TaskOptions({
  task,
  columns,
  boards,
  onView,
  onStart,
  onPause,
  onUnblock,
  onUrgent,
  onState,
  onOpenDetail,
  onOpenWorkflow,
  onDuplicate,
  onDelete,
}: PhoneTaskSheetProps) {
  const running = isRunning(task)
  const now = useNow(running)
  const time = summarizeTime(liveDedicatedHours(task, now), task.estimatedHours)
  const people = assignedNames(task).map((name) => name.split(' ')[0])
  const column = stateColumnOf(columns, task.state)
  const closed = isClosed(task)
  const isSubtask = Boolean(task.parentPath)
  const finish = (
    <button type="button" className={`tmp-btn ${running ? 'tmp-btn--primary' : 'tmp-btn--outline'}`} onClick={() => onState('Finalizada')}>
      <PhoneIcon name="check" size={15} strokeWidth={2.6} />
      Finalizar
    </button>
  )
  const row = (icon: PhoneIconName, label: string, value: ReactNode, onClick: () => void) => (
    <button type="button" className="tmp-row" onClick={onClick}>
      <PhoneIcon name={icon} size={18} className="tmp-row-icon" />
      <span className="tmp-row-label">{label}</span>
      {typeof value === 'string' ? <span className="tmp-row-value">{value}</span> : value}
      <Chevron />
    </button>
  )
  return (
    <>
      <div className="tmp-sheet-head">
        <span className="tmp-sheet-kicker">
          <span className="tmp-dot tmp-dot--state" data-state={column?.key} />
          {task.board}
          {task.project ? <span>· {task.project}</span> : null}
        </span>
        <span className="tmp-sheet-heading">{task.title}</span>
      </div>
      <div className="tmp-sheet-pair">
        {isPending(task) ? (
          <>
            <button type="button" className="tmp-btn tmp-btn--primary" onClick={onStart}><PlayIcon size={15} />Iniciar</button>
            {finish}
          </>
        ) : null}
        {running ? (
          <>
            <button type="button" className="tmp-btn tmp-btn--outline" onClick={onPause}><PauseIcon size={13} />Pausar</button>
            {finish}
          </>
        ) : null}
        {isBlocked(task) ? (
          <button type="button" className="tmp-btn tmp-btn--outline tmp-btn--wide" onClick={onUnblock}><PhoneIcon name="unlock" size={15} strokeWidth={2.2} />Desbloquear</button>
        ) : null}
        {closed ? (
          <button type="button" className="tmp-btn tmp-btn--outline tmp-btn--wide" onClick={() => onState('Pendiente')}><PhoneIcon name="restore" size={15} strokeWidth={2.2} />Reabrir</button>
        ) : null}
      </div>
      <div className="tmp-group">
        {row('state', 'Estado', column?.label ?? '', () => onView('state'))}
        {row('flag', 'Prioridad', (
          <span className={`tmp-prio tmp-prio--${priorityTone(task.priority)} tmp-prio--static`}><span className="tmp-prio-dot" />{priorityLabel(task.priority)}</span>
        ), () => onView('prio'))}
        {!isSubtask && boards.length > 1 ? row('board', 'Tablero', task.board, () => onView('board')) : null}
        {row('workflow', 'Workflow', task.workflow?.step || task.workflow?.name || 'Sin workflow', onOpenWorkflow)}
        {row('personAdd', 'Personas', people.length ? people.join(', ') : 'Sin asignar', onOpenDetail)}
        {row('folder', 'Proyecto', task.project || 'Sin proyecto', onOpenDetail)}
        {row('clock', 'Tiempo', time.hasEstimate
          ? `${formatHourNumber(time.spent)} / ${formatHourNumber(time.estimate)} h`
          : `${formatHourNumber(time.spent)} h · sin estimar`, onOpenDetail)}
        <button type="button" className="tmp-row tmp-row--accent" onClick={onOpenDetail}>
          <PhoneIcon name="external" size={18} className="tmp-row-icon" />
          <span className="tmp-row-label">Abrir detalle completo</span>
        </button>
      </div>
      <div className="tmp-group tmp-group--gap">
        {closed ? null : (
          <button type="button" className="tmp-row tmp-row--compact" onClick={onUrgent}>
            <PhoneIcon name="bolt" size={18} className="tmp-row-icon" />
            <span className="tmp-row-label">Marcar urgente</span>
            <span className="tmp-row-value">va primera</span>
          </button>
        )}
        {isSubtask ? null : (
          <button type="button" className="tmp-row tmp-row--compact" onClick={onDuplicate}>
            <PhoneIcon name="copy" size={18} className="tmp-row-icon" />
            <span className="tmp-row-label">Duplicar</span>
          </button>
        )}
        {closed ? null : (
          <button type="button" className="tmp-row tmp-row--compact" onClick={() => onState('Cancelada')}>
            <PhoneIcon name="cancel" size={18} className="tmp-row-icon" />
            <span className="tmp-row-label">Desestimar</span>
            <span className="tmp-row-value">a Canceladas</span>
          </button>
        )}
        <button type="button" className="tmp-row tmp-row--compact tmp-row--danger" onClick={onDelete}>
          <PhoneIcon name="trash" size={18} className="tmp-row-icon" />
          <span className="tmp-row-label">Eliminar</span>
        </button>
      </div>
    </>
  )
}
