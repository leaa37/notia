// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { TaskManagerPhone, type TaskManagerPhoneProps } from './TaskManagerPhone'
import type { TaskBoardExecuteResult, TaskBoardIntent } from '../../services/taskManagerService'
import type { TaskItem } from '../../types/taskManagerTypes'
import { COLUMNS, listsOf, makeBoard, makeTask, taskPath } from '../../testFixtures'

vi.mock('../../services/taskManagerService', async (original) => ({
  ...(await original<typeof import('../../services/taskManagerService')>()),
  readTaskDetail: vi.fn(async () => ({
    description: 'Reconstruir el endpoint.',
    comments: [{ commentId: 'c1', author: 'Gabriel', initials: 'GA', color: '#4FD1C5', when: 'ayer 18:20', text: 'Sigo con el endpoint.' }],
  })),
}))

const BOARD = makeBoard('default', {
  members: [{ name: 'Gabriel', color: '#4FD1C5', initials: 'GA', isOwner: true, isMe: true, taskCount: 1, role: 'Vos · Propietario' }],
  projects: [{ name: 'Remesas', color: '#4FD1C5', taskCount: 1 }],
  counts: { active: 3, inProgress: 1, pending: 2 },
})
const BOARDS = [BOARD, makeBoard('Equipo')]

const TASKS: TaskItem[] = [
  makeTask('Nota', { subtaskPaths: [taskPath('Paso')], subtaskTotal: 1, subtaskDone: 0 }),
  makeTask('Paso', { parentPath: taskPath('Nota') }),
  makeTask('Acceso', { priority: 'Urgente', assignees: ['Gabriel'], people: [{ name: 'Gabriel', initials: 'GA', color: '#4FD1C5', isMe: true }] }),
  makeTask('Banks', { state: 'En progreso', startedAtUnixMs: Date.now() - 60_000, estimatedHours: 8, dedicatedHours: 2, project: 'Remesas' }),
  makeTask('Vieja', { board: 'Equipo', state: 'Finalizada' }),
]

function renderPhone(overrides: Partial<TaskManagerPhoneProps> = {}) {
  const onIntent = vi.fn(async (intent: TaskBoardIntent): Promise<TaskBoardExecuteResult> => {
    void intent
    return { changed: true }
  })
  const props: TaskManagerPhoneProps = {
    boards: BOARDS, board: BOARD, columns: COLUMNS, lists: listsOf(TASKS, BOARDS), tasks: TASKS, visible: null, query: '', onQueryChange: vi.fn(),
    viewMode: 'board', collapsed: {}, onToggleCollapsed: vi.fn(), flashTaskId: null, archive: { finished: [], cancelled: [] }, finishedCount: 4,
    pomodoroRunning: false, pomodoro: <p>Panel del Pomodoro</p>, management: { view: null, loading: false, error: null },
    managementRequest: { divisionOffset: 0, rangeMode: 'auto', groupBy: 'task' }, onManagementRequestChange: vi.fn(),
    context: { libraryId: 'lib', libraryUserId: 'user-owner' }, generation: 1, canManageBoards: true, onSelectBoard: vi.fn(), onSelectTable: vi.fn(),
    onEditBoard: vi.fn(), onNewBoard: vi.fn(), onNewTask: vi.fn(), onUndo: vi.fn(), onRestore: vi.fn(), onDeleteArchived: vi.fn(),
    onIntent, onOpenTask: vi.fn(), onEditSource: vi.fn(), onComment: vi.fn(), onOpenWorkflow: vi.fn(), onOpenPeoplePanel: vi.fn(),
    ...overrides,
  }
  render(<TaskManagerPhone {...props} />)
  return { ...props, onIntent }
}

describe('TaskManagerPhone', () => {
  afterEach(cleanup)

  it('opens on what is in progress and changes state with the chips and the arrows', () => {
    renderPhone()
    expect(screen.getByRole('heading', { name: 'En progreso' })).toBeTruthy()
    expect(screen.getByText('2 / 5')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Estado anterior' }))
    expect(screen.getByRole('heading', { name: 'Pendiente' })).toBeTruthy()
    fireEvent.click(screen.getByRole('tab', { name: /Completado/ }))
    expect(screen.getByRole('heading', { name: 'Completado' })).toBeTruthy()
    expect(screen.queryByRole('button', { name: /^Agregar en/ })).toBeNull()
  })

  it('starts a task and changes its priority from the sheet', async () => {
    const { onIntent } = renderPhone()
    fireEvent.click(screen.getByRole('tab', { name: /Pendiente/ }))
    fireEvent.click(screen.getByRole('button', { name: 'Prioridad Urgente. Cambiar' }))
    const sheet = screen.getByRole('dialog', { name: 'Prioridad' })
    await act(async () => { fireEvent.click(within(sheet).getByRole('radio', { name: /Alta/ })) })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'change-priority', taskPath: taskPath('Acceso'), priority: 'Alta' })
    expect(screen.queryByRole('dialog')).toBeNull()
    await act(async () => { fireEvent.click(within(screen.getByRole('article', { name: 'Acceso' })).getByRole('button', { name: 'Iniciar' })) })
    expect(onIntent).toHaveBeenLastCalledWith({ kind: 'start-task', taskPath: taskPath('Acceso') })
    // The board follows it to its new state.
    expect(screen.getByRole('heading', { name: 'En progreso' })).toBeTruthy()
  })

  it('changes the state and the board of a task from its options', async () => {
    const { onIntent, onOpenWorkflow } = renderPhone()
    const open = () => {
      fireEvent.click(screen.getByRole('button', { name: 'Opciones de Banks' }))
      return within(screen.getByRole('dialog', { name: 'Opciones de la tarea' }))
    }
    fireEvent.click(open().getByRole('button', { name: /^Tablero/ }))
    await act(async () => { fireEvent.click(within(screen.getByRole('dialog', { name: 'Mover a otro tablero' })).getByRole('radio', { name: /Equipo/ })) })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'move-task-to-board', taskPath: taskPath('Banks'), board: 'Equipo' })
    fireEvent.click(open().getByRole('button', { name: /^Workflow/ }))
    expect(onOpenWorkflow).toHaveBeenCalledWith(expect.objectContaining({ title: 'Banks' }))
    fireEvent.click(open().getByRole('button', { name: /^Estado/ }))
    await act(async () => { fireEvent.click(within(screen.getByRole('dialog', { name: 'Estado' })).getByRole('radio', { name: /Bloqueado/ })) })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'change-state', taskPath: taskPath('Banks'), state: 'Bloqueada' })
    expect(screen.getByRole('heading', { name: 'Bloqueado' })).toBeTruthy()
  })

  it('opens the detail with its comments and saves the estimate', async () => {
    const { onIntent } = renderPhone()
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Banks' })) })
    expect(await screen.findByText('Sigo con el endpoint.')).toBeTruthy()
    expect(screen.getByText('Reconstruir el endpoint.')).toBeTruthy()
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: '16 h' })) })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'set-task-time', taskPath: taskPath('Banks'), estimatedHours: 16 })
    // The detail hides the sections; «Volver» brings them back.
    expect(screen.queryByRole('navigation', { name: 'Secciones' })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'default' }))
    expect(screen.getByRole('navigation', { name: 'Secciones' })).toBeTruthy()
  })

  it('goes from a task to its subtask and back', async () => {
    renderPhone()
    fireEvent.click(screen.getByRole('tab', { name: /Pendiente/ }))
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Nota' })) })
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Paso' })) })
    expect(screen.getByRole('heading', { name: 'Paso', level: 1 })).toBeTruthy()
    expect(screen.queryByRole('heading', { name: 'Subtareas' })).toBeNull()
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Subtarea de Nota' })) })
    expect(screen.getByRole('heading', { name: 'Nota', level: 1 })).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'default' }))
    expect(screen.getByRole('navigation', { name: 'Secciones' })).toBeTruthy()
  })

  it('offers «Ajustes» only to who can edit the board', () => {
    const { onEditBoard } = renderPhone()
    fireEvent.click(within(screen.getByRole('navigation', { name: 'Secciones' })).getByRole('button', { name: /Ajustes/ }))
    fireEvent.click(within(screen.getByRole('dialog', { name: 'Ajustes' })).getByRole('button', { name: /Editar tablero/ }))
    expect(onEditBoard).toHaveBeenCalledWith(BOARD)
    cleanup()
    renderPhone({ canManageBoards: false })
    expect(within(screen.getByRole('navigation', { name: 'Secciones' })).queryByRole('button', { name: /Ajustes/ })).toBeNull()
    expect(screen.queryByRole('button', { name: 'Editar tablero' })).toBeNull()
  })

  it('shows every board in the Tabla, with quick filters', async () => {
    const { onIntent, onSelectBoard } = renderPhone({ board: null })
    expect(screen.getByRole('region', { name: 'default' })).toBeTruthy()
    // A finished task is reopened from its circle.
    await act(async () => { fireEvent.click(within(screen.getByRole('region', { name: 'Equipo' })).getByRole('button', { name: 'Reabrir Vieja' })) })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'change-state', taskPath: taskPath('Vieja', 'Equipo'), state: 'Pendiente' })
    fireEvent.click(screen.getByRole('button', { name: /^Mías/ }))
    expect(screen.queryByRole('button', { name: 'Banks' })).toBeNull()
    expect(screen.getByRole('button', { name: 'Acceso' })).toBeTruthy()
    fireEvent.click(within(screen.getByRole('group', { name: 'Vista' })).getByRole('button', { name: 'Tablero' }))
    expect(onSelectBoard).toHaveBeenCalledWith('default', 'board')
  })
})
