// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import type { TaskBoardExecuteResult, TaskBoardIntent } from '../../services/taskManagerService'
import { COLUMNS, listsOf, makeBoard, makeTask, taskPath } from '../../testFixtures'
import { TaskTableView, type TaskTableViewProps } from './TaskTableView'

const BOARDS = [makeBoard('default'), makeBoard('Equipo')]
const SUBTASKS = [
  makeTask('Sub uno', { parentPath: taskPath('A') }),
  makeTask('Sub dos', { parentPath: taskPath('A'), state: 'Finalizada' }),
]
const TASKS = [
  makeTask('A', { subtaskPaths: SUBTASKS.map((task) => task.filePath), subtaskDone: 1, subtaskTotal: 2, estimatedHours: 4, dedicatedHours: 1 }),
  ...SUBTASKS,
  makeTask('B'),
  makeTask('C', { board: 'Equipo', state: 'Bloqueada', blockNote: 'Falta un acceso' }),
  ...Array.from({ length: 5 }, (_, index) => makeTask(`F${index}`, { board: 'Equipo', state: 'Finalizada' })),
]

function renderTable(props: Partial<TaskTableViewProps> = {}) {
  const onIntent = vi.fn<(intent: TaskBoardIntent) => Promise<TaskBoardExecuteResult>>(async () => ({ changed: true }))
  const handlers = {
    onToggleCollapsed: vi.fn(),
    onNewTask: vi.fn(),
    onOpenBoard: vi.fn(),
    onNewBoard: vi.fn(),
    onEditBoard: vi.fn(),
    onDeleteBoard: vi.fn(),
    onOpenTask: vi.fn(),
    onEditSource: vi.fn(),
    onComment: vi.fn(),
    onOpenWorkflow: vi.fn(),
    onOpenPeoplePanel: vi.fn(),
  }
  render(
    <TaskTableView
      boards={BOARDS}
      columns={COLUMNS}
      lists={listsOf(TASKS, BOARDS)}
      tasks={TASKS}
      visible={null}
      flashTaskId={null}
      collapsed={{}}
      canManageBoards
      onIntent={onIntent}
      {...handlers}
      {...props}
    />,
  )
  const board = (name: string) => screen.getByRole('region', { name })
  const row = (name: string) => screen.getAllByRole('row').find((node) => node.getAttribute('data-task-path') === (TASKS.find((task) => task.title === name)?.filePath)) as HTMLElement
  return { onIntent, board, row, ...handlers }
}

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
})

describe('TaskTableView', () => {
  it('shows every board as a group, with the finished tasks at the end', () => {
    const { board, row } = renderTable()
    expect(within(board('default')).getByRole('button', { name: 'Plegar default' }).textContent).toContain('2')
    expect(row('F2')).toBeTruthy()
    expect(row('F3')).toBeUndefined()
    fireEvent.click(within(board('Equipo')).getByRole('button', { name: /Ver 2 terminadas más/ }))
    expect(row('F4')).toBeTruthy()
  })

  it('changes the state from its cell', () => {
    const { onIntent, row } = renderTable()
    fireEvent.click(within(row('B')).getByRole('button', { name: /^Estado/ }))
    fireEvent.click(within(screen.getByRole('menu')).getByRole('menuitemradio', { name: /En progreso/ }))
    expect(onIntent).toHaveBeenCalledWith({ kind: 'change-state', taskPath: taskPath('B'), state: 'En progreso' })
  })

  it('edits the hours in place', () => {
    const { onIntent, row } = renderTable()
    const input = within(row('B')).getByRole('textbox', { name: 'Horas estimadas de B' })
    act(() => input.focus())
    fireEvent.change(input, { target: { value: '2,5' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    expect(onIntent).toHaveBeenCalledTimes(1)
    expect(onIntent).toHaveBeenCalledWith({ kind: 'set-task-time', taskPath: taskPath('B'), estimatedHours: 2.5 })
  })

  it('unfolds the subtasks as rows and adds one with Enter', () => {
    const { onIntent, row } = renderTable()
    expect(row('Sub uno')).toBeUndefined()
    fireEvent.click(within(row('A')).getByRole('button', { name: /ubtareas/ }))
    expect(row('Sub uno')).toBeTruthy()
    expect(row('Sub dos')).toBeTruthy()
    const input = screen.getByRole('textbox', { name: 'Agregar subtarea a A' })
    fireEvent.change(input, { target: { value: 'Sub tres' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'add-subtask', taskPath: taskPath('A'), title: 'Sub tres' })
  })

  it('moves a task to the board it is dropped on', async () => {
    const { onIntent, board, row } = renderTable()
    fireEvent.dragStart(row('B'))
    fireEvent.dragOver(board('Equipo'))
    expect(board('Equipo').classList.contains('is-drop')).toBe(true)
    await act(async () => { fireEvent.drop(board('Equipo')) })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'move-task-to-board', taskPath: taskPath('B'), board: 'Equipo' })
  })

  it('while searching shows only the boards with matches, open', () => {
    const { board } = renderTable({ visible: new Set([taskPath('C', 'Equipo')]), collapsed: { Equipo: true } })
    expect(screen.queryByRole('region', { name: 'default' })).toBeNull()
    expect(within(board('Equipo')).getByText('C')).toBeTruthy()
    cleanup()
    renderTable({ visible: new Set() })
    expect(screen.getByText('Sin coincidencias')).toBeTruthy()
  })

  it('sorts, edits and deletes boards from their menu', () => {
    const { onIntent, board, onEditBoard, onDeleteBoard, onNewTask } = renderTable()
    const open = (name: string) => {
      fireEvent.click(within(board(name)).getByRole('button', { name: `Opciones de ${name}` }))
      return screen.getByRole('menu')
    }
    let menu = open('default')
    expect((within(menu).getByRole('menuitem', { name: 'Subir' }) as HTMLButtonElement).disabled).toBe(true)
    expect((within(menu).getByRole('menuitem', { name: 'Eliminar tablero' }) as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(within(menu).getByRole('menuitem', { name: 'Bajar' }))
    expect(onIntent).toHaveBeenCalledWith({ kind: 'move-board', name: 'default', direction: 'down' })
    menu = open('Equipo')
    fireEvent.click(within(menu).getByRole('menuitem', { name: 'Editar tablero' }))
    expect(onEditBoard).toHaveBeenCalledWith(BOARDS[1])
    menu = open('Equipo')
    fireEvent.click(within(menu).getByRole('menuitem', { name: 'Eliminar tablero' }))
    expect(onDeleteBoard).toHaveBeenCalledWith(BOARDS[1])
    fireEvent.click(within(board('Equipo')).getByRole('button', { name: 'Nueva tarea en Equipo' }))
    expect(onNewTask).toHaveBeenCalledWith({ board: 'Equipo' })
  })

  it('does not offer to change the boards of a publication', () => {
    const { board } = renderTable({ canManageBoards: false })
    expect(screen.queryByRole('button', { name: 'Nuevo tablero' })).toBeNull()
    fireEvent.click(within(board('Equipo')).getByRole('button', { name: 'Opciones de Equipo' }))
    const menu = screen.getByRole('menu')
    expect(within(menu).getAllByRole('menuitem').map((item) => item.textContent)).toEqual(['Abrir tablero', 'Personas y proyectos'])
  })
})
