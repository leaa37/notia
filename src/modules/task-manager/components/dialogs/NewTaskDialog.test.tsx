// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { importTasks, pickTaskImportFolder, readTaskImportPreview } from '../../services/taskManagerService'
import { COLUMNS, makeBoard, makeTask, taskPath } from '../../testFixtures'
import { NewTaskDialog } from './NewTaskDialog'
import { TaskImportDialog } from './TaskImportDialog'

vi.mock('../../services/taskManagerService', () => ({ canPickTaskImportFolder: () => true, importTasks: vi.fn(), pickTaskImportFolder: vi.fn(), readTaskImportPreview: vi.fn() }))

afterEach(cleanup)

const BOARDS = [makeBoard('default'), makeBoard('Equipo', { projects: [{ name: 'Remesas', color: '#4FD1C5', taskCount: 0 }] })]
const TASKS = [
  makeTask('Abierta', { board: 'Equipo' }),
  makeTask('Cerrada', { board: 'Equipo', state: 'Finalizada' }),
  makeTask('Sub', { board: 'Equipo', parentPath: taskPath('Abierta', 'Equipo') }),
]

describe('NewTaskDialog', () => {
  function open(onSubmit = vi.fn(async () => ({ changed: true }))) {
    const onClose = vi.fn()
    render(<NewTaskDialog preset={{ board: 'default', state: 'Bloqueada' }} boards={BOARDS} columns={COLUMNS} tasks={TASKS} workflows={[]} onSubmit={onSubmit} onClose={onClose} />)
    return { onSubmit, onClose }
  }
  const field = (name: string) => screen.getByLabelText(name) as HTMLInputElement & HTMLSelectElement
  const options = (name: string) => within(field(name)).getAllByRole('option').map((option) => option.textContent)

  it('creates the task with what the person wrote', async () => {
    const { onSubmit, onClose } = open()
    expect(document.activeElement).toBe(field('Tarea'))
    expect(field('Estado').value).toBe('Bloqueada')
    expect(options('Estado')).toEqual(['Pendiente', 'En progreso', 'Bloqueado'])
    fireEvent.change(field('Tablero'), { target: { value: 'Equipo' } })
    expect(options('Subtarea de')).toEqual(['Ninguna', 'Abierta'])
    fireEvent.change(field('Tarea'), { target: { value: ' Revisar ' } })
    fireEvent.change(field('Proyecto'), { target: { value: 'Remesas' } })
    fireEvent.change(field('Estimación (h)'), { target: { value: '1,5' } })
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Crear tarea' })) })
    expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({
      kind: 'create-task', board: 'Equipo', title: 'Revisar', state: 'Bloqueada', priority: 'Media', project: 'Remesas', estimatedHours: 1.5, parentPath: '', workflowId: '',
    }))
    expect(onClose).toHaveBeenCalled()
  })

  it('stays open with the reason when it fails', async () => {
    const { onClose } = open(vi.fn(async () => { throw new Error('Ya existe una tarea con ese nombre.') }))
    fireEvent.change(field('Tarea'), { target: { value: 'Abierta' } })
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Crear tarea' })) })
    expect(screen.getByRole('alert').textContent).toBe('Ya existe una tarea con ese nombre.')
    expect(onClose).not.toHaveBeenCalled()
  })

  it('does not send hours that are not a number', () => {
    const { onSubmit } = open()
    fireEvent.change(field('Tarea'), { target: { value: 'X' } })
    fireEvent.change(field('Estimación (h)'), { target: { value: 'dos' } })
    fireEvent.click(screen.getByRole('button', { name: 'Crear tarea' }))
    expect(screen.getByRole('alert')).toBeTruthy()
    expect(onSubmit).not.toHaveBeenCalled()
  })
})

describe('TaskImportDialog', () => {
  const PREVIEW = {
    summary: '3 tareas en 1 tablero', canImport: true, boards: [{ name: 'Equipo', color: '#4FD1C5', isNew: true, tasks: 3 }],
    workflows: [{ name: 'Ciclo', isNew: true }], warnings: ['Una tarea no tenía estado.'], skipped: [{ name: 'Vieja', reason: 'ya está importada' }], skippedTotal: 1,
  }
  const CONTEXT = { libraryId: 'lib', libraryUserId: 'user' }

  it('shows what it would bring before importing', async () => {
    vi.mocked(readTaskImportPreview).mockResolvedValue(PREVIEW as Awaited<ReturnType<typeof readTaskImportPreview>>)
    vi.mocked(pickTaskImportFolder).mockResolvedValue({ token: 't1', name: 'Bóveda' })
    vi.mocked(importTasks).mockResolvedValue({ changed: true, summary: '3 tareas' })
    const onImported = vi.fn()
    render(<TaskImportDialog context={CONTEXT} onClose={vi.fn()} onImported={onImported} />)
    expect(await screen.findByText('3 tareas en 1 tablero')).toBeTruthy()
    expect(readTaskImportPreview).toHaveBeenLastCalledWith(CONTEXT, null)
    expect(screen.getByText('1 nota queda afuera')).toBeTruthy()
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Elegir carpeta…' })) })
    expect(readTaskImportPreview).toHaveBeenLastCalledWith(CONTEXT, 't1')
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Importar' })) })
    expect(importTasks).toHaveBeenCalledWith(CONTEXT, 't1')
    expect(onImported).toHaveBeenCalledWith('Importado: 3 tareas')
  })

  it('does not import when there is nothing new', async () => {
    vi.mocked(readTaskImportPreview).mockResolvedValue({ ...PREVIEW, canImport: false, summary: 'Nada nuevo' } as Awaited<ReturnType<typeof readTaskImportPreview>>)
    render(<TaskImportDialog context={CONTEXT} onClose={vi.fn()} onImported={vi.fn()} />)
    await screen.findByText('Nada nuevo')
    expect((screen.getByRole('button', { name: 'Importar' }) as HTMLButtonElement).disabled).toBe(true)
  })
})
