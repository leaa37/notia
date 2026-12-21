// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { readTaskWorkflowPreview, readTaskWorkflowView } from '../../services/taskManagerService'
import type { TaskWorkflow, TaskWorkflowView } from '../../types/taskWorkflowTypes'
import { makeTask, taskPath } from '../../testFixtures'
import { TaskWorkflowDialog } from './TaskWorkflowDialog'
import { WorkflowsDialog } from './WorkflowsDialog'

const confirm = vi.hoisted(() => vi.fn(async () => true))
vi.mock('../../../../context/confirmation/useConfirmationEngine', () => ({ useConfirmationEngine: () => ({ confirm }) }))
vi.mock('./WorkflowGraph', () => ({
  WorkflowGraph: ({ onPickNode }: { onPickNode?: (id: string) => void }) => (
    <button type="button" onClick={() => onPickNode?.('n2')}>diagrama</button>
  ),
}))
vi.mock('../../services/taskManagerService', () => ({ readTaskWorkflowView: vi.fn(), readTaskWorkflowPreview: vi.fn() }))

const CONTEXT = { libraryId: 'lib', libraryUserId: 'user' }
const PATH = taskPath('A')
const TEMPLATE: TaskWorkflow = { id: 'ciclo', name: 'Ciclo', start: 'a', nodes: [{ id: 'a', type: 'step', label: 'Desarrollar', next: null }] }

const NONE: TaskWorkflowView = {
  taskPath: PATH, taskTitle: 'A',
  workflowId: null, name: '', status: 'none', message: 'La tarea no tiene workflow.', currentLabel: null, question: null,
  graph: '', nodes: [], actions: [], history: [], templates: [{ id: 'ciclo', name: 'Ciclo' }],
}
const ACTIVE: TaskWorkflowView = {
  ...NONE,
  workflowId: 'ciclo',
  name: 'Ciclo',
  status: 'active',
  message: 'Paso 2 de 3',
  currentLabel: '¿Aprobado?',
  question: '¿Aprobado?',
  graph: 'flowchart TD',
  nodes: [
    { id: 'a', graphId: 'n0', label: 'Desarrollar', status: 'done', actionLabel: 'Volver', kind: 'step' },
    { id: 'b', graphId: 'n1', label: '¿Aprobado?', status: 'current', actionLabel: 'Actual', kind: 'decision' },
    { id: 'c', graphId: 'n2', label: 'Publicar', status: 'next', actionLabel: 'Saltar', kind: 'step' },
  ],
  actions: [{ label: 'Sí', branch: 'Sí' }, { label: 'No', branch: 'No' }],
  history: [{ title: 'Desarrollar', detail: 'Completado', when: '20/12 10:00', action: 'complete' }],
}

beforeEach(() => {
  confirm.mockClear()
  vi.mocked(readTaskWorkflowPreview).mockResolvedValue({ problems: [], graph: 'flowchart TD' })
})
afterEach(cleanup)

async function openTask(view: TaskWorkflowView, props: { onManageWorkflows?: () => void } = {}) {
  vi.mocked(readTaskWorkflowView).mockResolvedValue(view)
  const onIntent = vi.fn(async () => ({ changed: true }))
  render(<TaskWorkflowDialog task={makeTask('A')} context={CONTEXT} generation={1} onIntent={onIntent} onClose={vi.fn()} {...props} />)
  await screen.findByText(view.message)
  return onIntent
}

describe('TaskWorkflowDialog', () => {
  it('assigns a workflow to a task without one', async () => {
    const onIntent = await openTask(NONE)
    fireEvent.change(screen.getByRole('combobox', { name: 'Workflow' }), { target: { value: 'ciclo' } })
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Asignar' })) })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'set-task-workflow', taskPath: PATH, workflowId: 'ciclo' })
    expect(confirm).not.toHaveBeenCalled()
  })

  it('answers a decision, and jumps from the diagram or the list', async () => {
    const onIntent = await openTask(ACTIVE)
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'No' })) })
    expect(onIntent).toHaveBeenLastCalledWith({ kind: 'advance-workflow', taskPath: PATH, branch: 'No' })
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'diagrama' })) })
    expect(onIntent).toHaveBeenLastCalledWith({ kind: 'go-to-workflow-step', taskPath: PATH, stepId: 'c' })
    await act(async () => { fireEvent.change(screen.getByRole('combobox', { name: 'Ir a otro paso' }), { target: { value: 'a' } }) })
    expect(onIntent).toHaveBeenLastCalledWith({ kind: 'go-to-workflow-step', taskPath: PATH, stepId: 'a' })
    expect(screen.getByText('Historial (1)')).toBeTruthy()
  })

  it('asks before losing the history', async () => {
    const onIntent = await openTask(ACTIVE)
    confirm.mockResolvedValueOnce(false)
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Quitar' })) })
    expect(onIntent).not.toHaveBeenCalled()
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Quitar' })) })
    expect(onIntent).toHaveBeenCalledWith({ kind: 'set-task-workflow', taskPath: PATH, workflowId: '' })
  })

  it('offers to edit the templates only to who can', async () => {
    await openTask(NONE)
    expect(screen.queryByRole('button', { name: 'Editar workflows' })).toBeNull()
    cleanup()
    await openTask(NONE, { onManageWorkflows: vi.fn() })
    expect(screen.getByRole('button', { name: 'Editar workflows' })).toBeTruthy()
  })
})

describe('WorkflowsDialog', () => {
  function openTemplates() {
    const onIntent = vi.fn(async () => ({ changed: true }))
    render(<WorkflowsDialog workflows={[TEMPLATE]} tasks={[makeTask('A', { workflow: { workflowId: 'ciclo', name: 'Ciclo', status: 'active', step: 'x' } })]} context={CONTEXT} onIntent={onIntent} onClose={vi.fn()} />)
    return onIntent
  }

  it('creates a template once Rust finds nothing wrong', async () => {
    vi.mocked(readTaskWorkflowPreview).mockResolvedValueOnce({ problems: ['Ponele un nombre.'], graph: '' })
    const onIntent = openTemplates()
    fireEvent.click(screen.getByRole('button', { name: 'Nuevo workflow' }))
    expect(await screen.findByText('Ponele un nombre.')).toBeTruthy()
    const save = screen.getByRole('button', { name: 'Guardar workflow' }) as HTMLButtonElement
    expect(save.disabled).toBe(true)
    fireEvent.change(screen.getByRole('textbox', { name: 'Nombre' }), { target: { value: 'Corto' } })
    fireEvent.click(screen.getByRole('button', { name: 'Agregar paso' }))
    fireEvent.change(screen.getByRole('textbox', { name: 'Texto del paso 1' }), { target: { value: 'Hacer' } })
    await waitFor(() => expect(save.disabled).toBe(false))
    await act(async () => { fireEvent.click(save) })
    expect(onIntent).toHaveBeenCalledWith({
      kind: 'save-workflow',
      workflow: { id: '', name: 'Corto', start: 'paso-1', nodes: [{ id: 'paso-1', type: 'step', label: 'Hacer', next: null }] },
    })
    expect(within(screen.getByRole('dialog')).getByRole('heading', { name: 'Workflows' })).toBeTruthy()
    // The form went away with the focus: Escape still closes.
    expect(screen.getByRole('dialog').contains(document.activeElement)).toBe(true)
  })

  it('says how many tasks lose the template before deleting it', async () => {
    const onIntent = openTemplates()
    await act(async () => { fireEvent.click(screen.getByRole('button', { name: 'Eliminar Ciclo' })) })
    expect(confirm).toHaveBeenCalledWith(expect.objectContaining({ message: expect.stringContaining('usa 1 tarea') }))
    expect(onIntent).toHaveBeenCalledWith({ kind: 'delete-workflow', workflowId: 'ciclo' })
  })
})
