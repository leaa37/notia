// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, createEvent, fireEvent, render, screen, within } from '@testing-library/react'
import { TaskKanbanView, type TaskKanbanViewProps } from './TaskKanbanView'
import type { TaskBoardExecuteResult, TaskBoardIntent } from '../../services/taskManagerService'
import { COLUMNS, listsOf, makeBoard, makeTask, taskPath as path } from '../../testFixtures'

const BOARD = makeBoard('default')
const BOARDS = [BOARD]
const TASKS = [
  makeTask('A'),
  makeTask('B'),
  makeTask('C'),
  makeTask('D', { state: 'Bloqueada' }),
  makeTask('E', { state: 'Finalizada' }),
]

function renderBoard(props: Partial<TaskKanbanViewProps> = {}) {
  const onIntent = vi.fn<(intent: TaskBoardIntent) => Promise<TaskBoardExecuteResult>>(async () => ({ changed: true }))
  const handlers = {
    onToggleCollapsed: vi.fn(),
    onNewTask: vi.fn(),
    onOpenWorkflow: vi.fn(),
    onOpenTask: vi.fn(),
    onEditSource: vi.fn(),
    onComment: vi.fn(),
    onOpenProjectsPanel: vi.fn(),
  }
  const view = render(
    <TaskKanbanView
      board={BOARD}
      boards={BOARDS}
      columns={COLUMNS}
      lists={listsOf(props.tasks ?? TASKS, BOARDS)}
      tasks={TASKS}
      visible={null}
      showDescriptions
      collapsed={{}}
      flashTaskId={null}
      onIntent={onIntent}
      {...handlers}
      {...props}
    />,
  )
  const column = (name: string) => screen.getByRole('region', { name })
  const cardOrder = (name: string) => within(column(name)).queryAllByRole('article').map((node) => node.getAttribute('aria-label'))
  return { onIntent, view, column, cardOrder, ...handlers }
}

/** happy-dom drops `clientY` from drag event init, so it is set on the event. */
function dragAt(type: 'dragOver' | 'drop', element: HTMLElement, clientY: number) {
  const event = createEvent[type](element)
  Object.defineProperty(event, 'clientY', { value: clientY })
  fireEvent(element, event)
}

/** Lays out the cards of each column one below the other, 100 px each. */
function stackCards() {
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const siblings = Array.from(this.parentElement?.children ?? []).filter((node) => node.hasAttribute('data-drag-path'))
    const index = siblings.indexOf(this)
    const top = Math.max(0, index) * 100
    const height = index >= 0 ? 100 : 0
    return { top, bottom: top + height, height, left: 0, right: 200, width: index >= 0 ? 200 : 0, x: 0, y: top, toJSON: () => ({}) } as DOMRect
  })
}

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
})

describe('TaskKanbanView columns', () => {
  it('renders a column per state with its count and buttons', () => {
    const { column, cardOrder } = renderBoard()
    const regions = screen.getAllByRole('region').map((node) => node.getAttribute('aria-label'))
    expect(regions).toEqual(['Pendiente', 'En progreso', 'Bloqueado', 'Completado', 'Cancelado'])
    const pending = column('Pendiente')
    expect(pending.getAttribute('data-state')).toBe('pending')
    expect(within(pending).getByText('3')).toBeTruthy()
    expect(cardOrder('Pendiente')).toEqual(['A', 'B', 'C'])
    expect(within(pending).getByRole('button', { name: 'Agregar tarea en Pendiente' })).toBeTruthy()
    expect(within(pending).getByRole('button', { name: 'Plegar Pendiente' })).toBeTruthy()
    // A task does not start finished.
    expect(within(column('Completado')).queryByRole('button', { name: /Agregar tarea/ })).toBeNull()
  })

  it('keeps the empty columns open and expands the ones the person folded', () => {
    const { onToggleCollapsed, column } = renderBoard({ collapsed: { 'in-progress': true } })
    expect(within(column('Cancelado')).getByText('Soltá una tarea acá')).toBeTruthy()
    const collapsed = screen.getByRole('region', { name: 'En progreso, plegada' })
    fireEvent.click(within(collapsed).getByRole('button', { name: 'Expandir En progreso' }))
    expect(onToggleCollapsed).toHaveBeenCalledWith('in-progress', false)
  })

  it('follows the collapsed state the shell keeps', () => {
    const { onToggleCollapsed, column } = renderBoard({ collapsed: { pending: true, 'in-progress': false } })
    expect(screen.getByRole('region', { name: 'Pendiente, plegada' })).toBeTruthy()
    fireEvent.click(within(column('Bloqueado')).getByRole('button', { name: 'Plegar Bloqueado' }))
    expect(onToggleCollapsed).toHaveBeenCalledWith('blocked', true)
    expect(within(column('En progreso')).getByText('Soltá una tarea acá')).toBeTruthy()
  })

  it('says «Sin coincidencias» when the search empties a column', () => {
    const { column, cardOrder } = renderBoard({ visible: new Set([path('A')]) })
    expect(cardOrder('Pendiente')).toEqual(['A'])
    expect(within(column('Bloqueado')).getByText('Sin coincidencias')).toBeTruthy()
  })

  it('starts a new task in the state of the column', () => {
    const { onNewTask, column } = renderBoard()
    fireEvent.click(within(column('Pendiente')).getByRole('button', { name: 'Agregar tarea en Pendiente' }))
    fireEvent.click(within(column('Bloqueado')).getByRole('button', { name: 'Agregar tarea' }))
    expect(onNewTask).toHaveBeenNthCalledWith(1, { board: 'default', state: 'Pendiente' })
    expect(onNewTask).toHaveBeenNthCalledWith(2, { board: 'default', state: 'Bloqueada' })
  })

  it('shows the finished tasks in pages', () => {
    const { cardOrder, column } = renderBoard({ tasks: Array.from({ length: 23 }, (_, index) => makeTask(`F${index}`, { state: 'Finalizada' })) })
    expect(cardOrder('Completado')).toHaveLength(20)
    fireEvent.click(within(column('Completado')).getByRole('button', { name: /Ver 3 más/ }))
    expect(cardOrder('Completado')).toHaveLength(23)
  })
})

describe('TaskKanbanView drag and drop', () => {
  it('drops a card at the end of another column', () => {
    const { onIntent, column } = renderBoard()
    fireEvent.dragStart(within(column('Pendiente')).getByRole('article', { name: 'A' }))
    fireEvent.dragOver(column('Bloqueado'))
    expect(column('Bloqueado').classList.contains('is-drop')).toBe(true)
    fireEvent.drop(column('Bloqueado'))
    expect(onIntent).toHaveBeenCalledWith({
      kind: 'place-task',
      taskPath: path('A'),
      orderedPaths: [path('D'), path('A')],
      state: 'Bloqueada',
    })
  })

  it('reorders inside a column and shows the card there until the backend answers', async () => {
    stackCards()
    let answer: (value: TaskBoardExecuteResult) => void = () => {}
    const { onIntent, column, cardOrder } = renderBoard()
    onIntent.mockImplementationOnce(() => new Promise((resolve) => {
      answer = resolve
    }))
    fireEvent.dragStart(within(column('Pendiente')).getByRole('article', { name: 'C' }))
    dragAt('dragOver', column('Pendiente'), 10)
    expect(column('Pendiente').querySelector('.tm-drop-slot')).toBeTruthy()
    dragAt('drop', column('Pendiente'), 10)
    expect(onIntent).toHaveBeenCalledWith({
      kind: 'place-task',
      taskPath: path('C'),
      orderedPaths: [path('C'), path('A'), path('B')],
    })
    expect(cardOrder('Pendiente')).toEqual(['C', 'A', 'B'])
    await act(async () => {
      answer({ changed: true })
    })
    expect(cardOrder('Pendiente')).toEqual(['A', 'B', 'C'])
  })

  it('finishes a task dropped on «Completado»; the finished ones are not sorted by hand', () => {
    const { onIntent, column } = renderBoard()
    fireEvent.dragStart(within(column('Pendiente')).getByRole('article', { name: 'B' }))
    fireEvent.drop(column('Completado'))
    expect(onIntent).toHaveBeenCalledWith({ kind: 'place-task', taskPath: path('B'), orderedPaths: [path('B'), path('E')], state: 'Finalizada' })
    onIntent.mockClear()
    fireEvent.dragStart(within(column('Completado')).getByRole('article', { name: 'E' }))
    fireEvent.drop(column('Completado'))
    expect(onIntent).not.toHaveBeenCalled()
  })

  it('expands a collapsed column a card is dropped on', () => {
    const { onIntent, onToggleCollapsed } = renderBoard({ collapsed: { 'in-progress': true } })
    fireEvent.dragStart(screen.getByRole('article', { name: 'B' }))
    const collapsed = screen.getByRole('region', { name: 'En progreso, plegada' })
    fireEvent.dragOver(collapsed)
    fireEvent.drop(collapsed)
    expect(onToggleCollapsed).toHaveBeenCalledWith('in-progress', false)
    expect(onIntent).toHaveBeenCalledWith({ kind: 'place-task', taskPath: path('B'), orderedPaths: [path('B')], state: 'En progreso' })
  })

  it('does not drag a card with an open popover or subtasks', () => {
    const { onIntent, column } = renderBoard()
    const card = within(column('Pendiente')).getByRole('article', { name: 'A' })
    fireEvent.click(within(card).getByRole('button', { name: 'Agregar subtareas' }))
    expect(card.getAttribute('draggable')).toBe('false')
    fireEvent.dragStart(card)
    fireEvent.drop(column('Bloqueado'))
    expect(onIntent).not.toHaveBeenCalled()
  })

  it('drags with a long press of a finger', () => {
    vi.useFakeTimers()
    const { onIntent, view, column } = renderBoard()
    const root = view.container.querySelector<HTMLElement>('.tm-kanban')!
    root.setPointerCapture = vi.fn()
    vi.spyOn(document, 'elementFromPoint').mockReturnValue(column('Bloqueado'))
    const card = within(column('Pendiente')).getByRole('article', { name: 'B' })
    fireEvent.pointerDown(card, { pointerId: 3, pointerType: 'touch', clientX: 20, clientY: 20 })
    act(() => {
      vi.advanceTimersByTime(400)
    })
    expect(view.container.querySelector('.tm-drag-ghost')?.textContent).toBe('B')
    fireEvent.pointerMove(root, { pointerId: 3, pointerType: 'touch', clientX: 400, clientY: 20 })
    fireEvent.pointerUp(root, { pointerId: 3, pointerType: 'touch', clientX: 400, clientY: 20 })
    expect(onIntent).toHaveBeenCalledWith({
      kind: 'place-task',
      taskPath: path('B'),
      orderedPaths: [path('D'), path('B')],
      state: 'Bloqueada',
    })
  })

  it('does not drag when the finger moves before the long press', () => {
    vi.useFakeTimers()
    const { onIntent, view, column } = renderBoard()
    const root = view.container.querySelector<HTMLElement>('.tm-kanban')!
    const card = within(column('Pendiente')).getByRole('article', { name: 'B' })
    fireEvent.pointerDown(card, { pointerId: 4, pointerType: 'touch', clientX: 20, clientY: 20 })
    fireEvent.pointerMove(root, { pointerId: 4, pointerType: 'touch', clientX: 20, clientY: 60 })
    act(() => {
      vi.advanceTimersByTime(400)
    })
    fireEvent.pointerUp(root, { pointerId: 4, pointerType: 'touch', clientX: 20, clientY: 60 })
    expect(onIntent).not.toHaveBeenCalled()
  })
})
