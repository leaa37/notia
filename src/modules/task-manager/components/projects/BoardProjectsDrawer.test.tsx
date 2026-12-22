// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { BoardProjectsDrawer, type BoardProjectsDrawerProps } from './BoardProjectsDrawer'
import type { TaskPaletteColor } from '../../types/taskBoardTypes'
import type { Board } from '../../types/taskManagerTypes'

const PALETTE: TaskPaletteColor[] = [
  { name: 'Teal', color: '#4FD1C5' },
  { name: 'Periwinkle', color: '#6C8EFF' },
  { name: 'Violeta', color: '#A78BFA' },
  { name: 'Oro', color: '#D9B44A' },
]

const BOARD: Board = {
  name: 'default',
  color: '#6C8EFF',
  activityHoursPerDay: 9,
  contexto: '#Laboral',
  plan: {
    dayStartMinutes: 540,
    dayEndMinutes: 1080,
    workDays: [true, true, true, true, true, false, false],
    sprintWeeks: 2,
    sprintStartWeekday: 0,
    sprintAnchor: null,
    divisionsPerYear: 4,
    divisionPrefix: 'Q',
    yearStartMonth: 1,
  },
  projects: [{ name: 'Rediseño', color: '#A78BFA', taskCount: 3 }],
  counts: { active: 9, inProgress: 2, pending: 7 },
  nextProjectColor: '#D9B44A',
}

function renderDrawer(overrides: Partial<BoardProjectsDrawerProps> = {}) {
  const props: BoardProjectsDrawerProps = {
    open: true,
    board: BOARD,
    palette: PALETTE,
    onClose: vi.fn(),
    onAddProject: vi.fn(async () => {}),
    onRemoveProject: vi.fn(async () => {}),
    ...overrides,
  }
  const view = render(<BoardProjectsDrawer {...props} />)
  return { ...view, props }
}

describe('BoardProjectsDrawer', () => {
  afterEach(cleanup)

  it('renders nothing while closed', () => {
    renderDrawer({ open: false })
    expect(screen.queryByRole('dialog')).toBeNull()
  })

  it('shows the error when adding fails and keeps what was typed', async () => {
    renderDrawer({ onAddProject: vi.fn(async () => { throw new Error('El nombre no es válido.') }) })
    const input = screen.getByRole('textbox', { name: 'Agregar proyecto' })
    fireEvent.change(input, { target: { value: 'Ana' } })
    fireEvent.click(screen.getByRole('button', { name: 'Agregar' }))
    expect(await screen.findByText('El nombre no es válido.')).toBeTruthy()
    expect((input as HTMLInputElement).value).toBe('Ana')
  })

  it('disables the buttons while a project is being removed', async () => {
    let finish: () => void = () => {}
    const onRemoveProject = vi.fn(() => new Promise<void>((resolve) => { finish = resolve }))
    renderDrawer({ onRemoveProject })
    const remove = screen.getByRole('button', { name: 'Eliminar el proyecto Rediseño' }) as HTMLButtonElement
    fireEvent.click(remove)
    expect(onRemoveProject).toHaveBeenCalledWith('Rediseño')
    expect(remove.disabled).toBe(true)
    finish()
    await waitFor(() => expect(remove.disabled).toBe(false))
  })

  it('adds a project with the next color preselected or the one picked', async () => {
    const { props } = renderDrawer()
    expect(screen.getByRole('dialog', { name: 'Proyectos del tablero' })).toBeTruthy()
    expect(document.activeElement).toBe(screen.getByRole('textbox', { name: 'Agregar proyecto' }))
    expect(screen.getByText('3 tareas')).toBeTruthy()
    expect(screen.getByRole('radio', { name: 'Oro' }).getAttribute('aria-checked')).toBe('true')

    const input = screen.getByRole('textbox', { name: 'Agregar proyecto' })
    fireEvent.change(input, { target: { value: 'Migración' } })
    fireEvent.click(screen.getByRole('button', { name: 'Agregar' }))
    await waitFor(() => expect(props.onAddProject).toHaveBeenCalledWith('Migración', '#D9B44A'))

    fireEvent.click(screen.getByRole('radio', { name: 'Periwinkle' }))
    fireEvent.change(input, { target: { value: 'Soporte' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitFor(() => expect(props.onAddProject).toHaveBeenLastCalledWith('Soporte', '#6C8EFF'))
  })

  it('follows the next project color the board gets', () => {
    const { rerender, props } = renderDrawer()
    rerender(<BoardProjectsDrawer {...props} board={{ ...BOARD, nextProjectColor: '#4FD1C5' }} />)
    expect(screen.getByRole('radio', { name: 'Teal' }).getAttribute('aria-checked')).toBe('true')
  })

  it('warns about a duplicate project and removes a project', async () => {
    const { props } = renderDrawer()
    fireEvent.change(screen.getByRole('textbox', { name: 'Agregar proyecto' }), { target: { value: 'rediseno' } })
    expect(screen.getByText('Ya existe un proyecto con ese nombre.')).toBeTruthy()
    expect((screen.getByRole('button', { name: 'Agregar' }) as HTMLButtonElement).disabled).toBe(true)

    fireEvent.click(screen.getByRole('button', { name: 'Eliminar el proyecto Rediseño' }))
    await waitFor(() => expect(props.onRemoveProject).toHaveBeenCalledWith('Rediseño'))
    expect(screen.getByText('Al eliminar un proyecto, sus tareas quedan sin proyecto.')).toBeTruthy()
  })

  it('shows the empty projects message', () => {
    renderDrawer({ board: { ...BOARD, projects: [] } })
    expect(screen.getByText('Todavía no hay proyectos en este tablero.')).toBeTruthy()
  })

  it('closes with Escape, the X and the overlay, and clears the fields', () => {
    const onClose = vi.fn()
    const { rerender, props, container } = renderDrawer({ onClose })
    fireEvent.change(screen.getByRole('textbox', { name: 'Agregar proyecto' }), { target: { value: 'Ana' } })

    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Agregar proyecto' }), { key: 'Escape' })
    expect(onClose).toHaveBeenCalledTimes(1)
    fireEvent.click(screen.getByRole('button', { name: 'Cerrar panel' }))
    expect(onClose).toHaveBeenCalledTimes(2)

    const overlay = container.querySelector('.tbp-overlay')!
    fireEvent.click(overlay)
    expect(onClose).toHaveBeenCalledTimes(2)
    fireEvent.pointerDown(overlay)
    fireEvent.click(overlay)
    expect(onClose).toHaveBeenCalledTimes(3)

    rerender(<BoardProjectsDrawer {...props} open={false} />)
    rerender(<BoardProjectsDrawer {...props} open />)
    expect((screen.getByRole('textbox', { name: 'Agregar proyecto' }) as HTMLInputElement).value).toBe('')
  })
})
