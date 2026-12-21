import type { CSSProperties } from 'react'
import type { TaskStateColumn } from '../../types/taskBoardTypes'
import type { Board, TaskItem } from '../../types/taskManagerTypes'
import { FixedMenu } from './FixedMenu'
import { Icon, type IconName } from './icons'
import { assignedNames, formatHourNumber, isBlocked, isClosed, isRunning, priorityLabel, priorityTone, stateColumnOf } from './taskDisplay'
import { useTaskActions } from './taskInteractions'
import type { MenuState } from './taskViewTypes'

interface TaskMenuProps {
  task: TaskItem
  menu: MenuState
  columns: TaskStateColumn[]
  boards: Board[]
  expanded: boolean
}

type MenuEntry =
  | { kind: 'separator'; id: string }
  | {
    kind: 'item'
    id: string
    label: string
    icon: IconName
    run: () => void
    tone?: 'teal' | 'teal-icon' | 'coral'
    hint?: string
    hintTone?: string
    arrow?: boolean
  }

/** What the ⋯ menu offers for the task as it is now. */
function useMenuEntries(task: TaskItem, columns: TaskStateColumn[], boards: Board[], expanded: boolean): MenuEntry[] {
  const actions = useTaskActions()
  const run = (action: () => void) => () => {
    actions.closeMenu(true)
    action()
  }
  const openPop = (kind: 'people' | 'project' | 'time') => () => {
    actions.closeMenu(false)
    actions.openPop(task, kind)
  }
  const path = task.filePath
  const isSubtask = Boolean(task.parentPath)
  const closed = isClosed(task)
  const entries: MenuEntry[] = []
  const item = (entry: Omit<Extract<MenuEntry, { kind: 'item' }>, 'kind'>) => entries.push({ kind: 'item', ...entry })
  const separator = (id: string) => entries.push({ kind: 'separator', id: `sep-${id}` })
  const finish = () => {
    actions.closeMenu(true)
    actions.leave(task, 'finish')
  }

  if (closed) {
    item({ id: 'reopen', label: 'Reabrir', icon: 'undo', tone: 'teal-icon', run: run(() => actions.changeState(task, 'Pendiente')) })
  } else if (isRunning(task)) {
    item({ id: 'pause', label: 'Pausar', icon: 'pause', run: run(() => void actions.send({ kind: 'pause-task', taskPath: path }, path)) })
    item({ id: 'finish', label: 'Finalizar', icon: 'check', tone: 'teal', run: finish })
  } else if (isBlocked(task)) {
    item({ id: 'unblock', label: 'Desbloquear', icon: 'play', run: run(() => void actions.send({ kind: 'unblock-task', taskPath: path }, path)) })
  } else {
    item({ id: 'start', label: 'Iniciar', icon: 'play', tone: 'teal-icon', run: run(() => void actions.send({ kind: 'start-task', taskPath: path }, path)) })
    item({ id: 'finish', label: 'Finalizar', icon: 'check', run: finish })
  }
  if (!closed) {
    item({
      id: 'urgent',
      label: 'Marcar urgente',
      icon: 'bolt',
      hint: 'va primera',
      run: run(() => void actions.send({ kind: 'mark-urgent', taskPath: path }).then((ok) => { if (ok) actions.flashTask(path) })),
    })
  }
  separator('run')
  item({
    id: 'state',
    label: 'Cambiar estado',
    icon: 'state',
    hint: stateColumnOf(columns, task.state)?.label ?? '',
    arrow: true,
    run: () => actions.showMenuView('state'),
  })
  item({
    id: 'priority',
    label: 'Prioridad',
    icon: 'flag',
    hint: priorityLabel(task.priority),
    hintTone: priorityTone(task.priority),
    arrow: true,
    run: () => actions.showMenuView('prio'),
  })
  if (!isSubtask && boards.length > 1) {
    item({ id: 'board', label: 'Mover a otro tablero', icon: 'board', arrow: true, run: () => actions.showMenuView('board') })
  }
  item({
    id: 'workflow',
    label: 'Workflow',
    icon: 'workflow',
    hint: task.workflow?.step ?? '',
    run: run(() => actions.openWorkflow(task)),
  })
  separator('move')
  item({
    id: 'rename',
    label: 'Renombrar',
    icon: 'pencil',
    run: () => {
      actions.closeMenu(false)
      actions.startRename(task)
    },
  })
  const people = assignedNames(task)
  item({ id: 'people', label: 'Asignar personas', icon: 'people', hint: people.length ? String(people.length) : '', run: openPop('people') })
  item({ id: 'project', label: 'Cambiar proyecto', icon: 'folder', hint: task.project ?? '', run: openPop('project') })
  item({
    id: 'time',
    label: 'Estimar tiempo',
    icon: 'clock',
    hint: task.estimatedHours > 0 ? `${formatHourNumber(task.estimatedHours)} h` : '',
    run: openPop('time'),
  })
  if (!isSubtask) {
    item({
      id: 'subtasks',
      label: expanded ? 'Ocultar subtareas' : 'Subtareas',
      icon: 'checklist',
      hint: task.subtaskTotal ? `${task.subtaskDone ?? 0}/${task.subtaskTotal}` : '',
      run: run(() => actions.toggleExpanded(task)),
    })
    separator('edit')
    item({ id: 'duplicate', label: 'Duplicar', icon: 'copy', run: run(() => void actions.send({ kind: 'duplicate-task', taskPath: path }, path)) })
  }
  separator('duplicate')
  if (isBlocked(task)) {
    item({ id: 'block-note', label: 'Motivo del bloqueo', icon: 'alert', run: () => actions.showMenuView('block-note') })
  }
  item({ id: 'source', label: 'Editar nota', icon: 'note', run: run(() => actions.editSource(task)) })
  item({ id: 'comment', label: 'Agregar comentario', icon: 'commentPlain', run: run(() => actions.comment(task)) })
  separator('notes')
  if (!closed) {
    item({ id: 'cancel', label: 'Desestimar', icon: 'cancel', hint: 'a Canceladas', run: () => actions.leave(task, 'cancel') })
  }
  item({ id: 'delete', label: 'Eliminar', icon: 'trash', tone: 'coral', run: () => actions.leave(task, 'delete') })
  return entries
}

interface ChoiceOption {
  key: string
  label: string
  /** Color of its square: a state key or the color of a board. */
  stateKey?: string
  color?: string
  count?: number
  current: boolean
  pick: () => void
}

/** The ⋯ menu of a task, with its «Cambiar estado» and «Mover a otro tablero» submenus. */
export function TaskMenu({ task, menu, columns, boards, expanded }: TaskMenuProps) {
  const actions = useTaskActions()
  const entries = useMenuEntries(task, columns, boards, expanded)
  const isChoice = menu.view === 'state' || menu.view === 'board'
  const heading = menu.view === 'state' ? 'Cambiar estado' : 'Mover a otro tablero'
  const options: ChoiceOption[] = menu.view === 'state'
    ? columns.map((column) => ({
      key: column.key,
      label: column.label,
      stateKey: column.key,
      current: column.state === task.state,
      pick: () => actions.changeState(task, column.state),
    }))
    : boards.map((board) => ({
      key: board.name,
      label: board.name,
      color: board.color,
      count: board.counts.active,
      current: board.name === task.board,
      pick: () => actions.moveToBoard(task, board.name),
    }))
  return (
    <FixedMenu
      anchor={menu.anchor}
      align={menu.align}
      width={menu.direct ? 210 : 264}
      estimatedHeight={isChoice ? 60 + options.length * 36 : 540}
      role="menu"
      ariaLabel={menu.direct ? `Estado de ${task.title}` : `Opciones de ${task.title}`}
      trigger={menu.trigger}
      focusKey={menu.view}
      onClose={actions.closeMenu}
      onEscape={isChoice && !menu.direct ? () => actions.showMenuView('menu') : undefined}
      className="tm-task-menu"
    >
      {isChoice ? (
        <>
          {menu.direct ? <span className="tm-caps tm-fmenu-caption">Estado</span> : (
            <button type="button" role="menuitem" className="tm-mi tm-fmenu-back" onClick={() => actions.showMenuView('menu')}>
              <Icon name="chevronLeft" size={12} strokeWidth={2.6} />
              {heading}
            </button>
          )}
          {options.map((option) => (
            <button
              key={option.key}
              type="button"
              role="menuitemradio"
              aria-checked={option.current}
              data-autofocus={option.current ? true : undefined}
              data-state={option.stateKey}
              className={`tm-mi${option.current ? ' is-selected' : ''}`}
              onClick={() => {
                actions.closeMenu(true)
                if (!option.current) option.pick()
              }}
            >
              <span className="tm-square" style={option.color ? ({ '--tm-dot': option.color } as CSSProperties) : undefined} />
              <span className="tm-grow tm-ellipsis">{option.label}</span>
              {option.count !== undefined ? <span className="tm-mi-count">{option.count}</span> : null}
              {option.current ? <Icon name="check" size={14} strokeWidth={2.6} className="tm-check" /> : null}
            </button>
          ))}
        </>
      ) : (
        <>
          <span className="tm-fmenu-head" data-state={stateColumnOf(columns, task.state)?.key}>
            <span className="tm-dot tm-dot--8" />
            <span className="tm-ellipsis">{task.title}</span>
          </span>
          {entries.map((entry) => (entry.kind === 'separator' ? (
            <span key={entry.id} className="tm-fmenu-sep" role="separator" />
          ) : (
            <button
              key={entry.id}
              type="button"
              role="menuitem"
              className={`tm-mi${entry.tone ? ` is-${entry.tone}` : ''}`}
              aria-haspopup={entry.arrow ? 'menu' : undefined}
              onClick={entry.run}
            >
              <Icon name={entry.icon} size={15} className="tm-mi-icon" />
              <span className="tm-grow">{entry.label}</span>
              {entry.hint ? (
                <span className={`tm-mi-hint tm-ellipsis${entry.hintTone ? ` tm-tone-${entry.hintTone}` : ''}`}>{entry.hint}</span>
              ) : null}
              {entry.arrow ? <Icon name="chevronRight" size={12} strokeWidth={2.4} className="tm-mi-arrow" /> : null}
            </button>
          )))}
        </>
      )}
    </FixedMenu>
  )
}
