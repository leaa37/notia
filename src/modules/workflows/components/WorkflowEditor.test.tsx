// @vitest-environment happy-dom
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { ReactFlowProvider } from '@xyflow/react'
import type { Palette, WorkflowDetail } from '../types/workflowsTypes'

const service = vi.hoisted(() => ({
  getWorkflow: vi.fn(),
  editWorkflow: vi.fn(),
  saveWorkflow: vi.fn(),
  runWorkflow: vi.fn(),
  getWorkflowRun: vi.fn(),
  getWorkflowImage: vi.fn(),
  cancelWorkflowRun: vi.fn(),
  answerWorkflowApproval: vi.fn(),
  subscribeToWorkflowRuns: vi.fn(() => Promise.resolve(() => undefined)),
  workflowsErrorMessage: (reason: unknown) => String((reason as { message?: string })?.message ?? reason),
}))
vi.mock('../services/workflowsService', () => service)

import { WorkflowEditor } from './WorkflowEditor'
import { WorkflowPalette } from './WorkflowPalette'
import { WorkflowCanvasNode } from './WorkflowCanvasNode'

const LIBRARY = { id: 'lib-1', name: 'gaia', path: 'C:/gaia' }

const PALETTE: Palette = {
  scripts: [{ name: 'leer_csv', description: 'Lee gastos', readOnly: true, inputs: [{ name: 'path', type: 'string', required: true, description: '' }], outputs: [{ name: 'gastos', type: 'array', required: false, description: '' }, { name: 'result', type: 'any', required: false, description: '' }] }],
  image: { available: false, reason: 'Las imágenes se generan en la PC con Windows o Linux.' },
  agents: [],
  toolModes: [{ id: 'none', label: 'Sin herramientas' }],
  aspects: ['1:1'],
  types: ['string', 'array'],
  canRun: false,
  runUnavailable: 'Los workflows corren en una computadora con Notia, no en Android: acá se pueden ver y editar.',
}

function detail(valid: boolean): WorkflowDetail {
  return {
    workflow: { version: 1, name: 'gastos', description: '', inputs: [], outputs: [], nodes: [{ id: 'leer_csv', kind: 'script', script: 'leer_csv', position: { x: 100, y: 0 }, values: {} }], edges: [] },
    validation: {
      valid,
      errors: valid ? [] : [{ node: 'leer_csv', port: 'path', message: 'Es requerida: conectale un cable o escribí un valor.' }],
      warnings: [],
      readOnly: true,
      order: ['leer_csv'],
      ports: {
        $input: { inputs: [], outputs: [] },
        $output: { inputs: [], outputs: [] },
        leer_csv: { inputs: [{ name: 'path', type: 'string', required: true, description: '' }, { name: '$run', type: 'control', required: false, description: '' }], outputs: PALETTE.scripts[0].outputs },
      },
      compatibility: { array: ['array', 'string', 'any'], string: ['string', 'any'], any: ['string', 'array', 'any'], control: ['control'] },
    },
  }
}

beforeAll(() => {
  // React Flow measures its nodes.
  globalThis.ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} } as unknown as typeof ResizeObserver
})

describe('WorkflowPalette', () => {
  afterEach(cleanup)

  it('adds a node with a tap on «Agregar», without dragging', () => {
    const onAdd = vi.fn()
    render(<WorkflowPalette palette={PALETTE} loading={false} onAdd={onAdd} onRefresh={() => undefined} />)
    fireEvent.click(screen.getByRole('button', { name: 'Agregar el script leer_csv' }))
    expect(onAdd).toHaveBeenCalledWith({ kind: 'script', script: 'leer_csv' })
    fireEvent.click(screen.getByRole('button', { name: 'Agregar un nodo IA' }))
    expect(onAdd).toHaveBeenLastCalledWith({ kind: 'ai' })
    // The Image node says why this device does not draw.
    expect(screen.getAllByText('Las imágenes se generan en la PC con Windows o Linux.').length).toBeGreaterThan(0)
    fireEvent.change(screen.getByRole('searchbox', { name: 'Buscar un script' }), { target: { value: 'otro' } })
    expect(screen.queryByText('leer_csv')).toBeNull()
  })
})

describe('WorkflowCanvasNode', () => {
  afterEach(cleanup)

  it('connects with a tap on an output and then an input, and dims the inputs that do not fit', () => {
    const onTapPort = vi.fn()
    const props = {
      id: 'n',
      type: 'workflow' as const,
      selected: false,
      dragging: false,
      zIndex: 0,
      isConnectable: true,
      positionAbsoluteX: 0,
      positionAbsoluteY: 0,
      selectable: true,
      deletable: false,
      draggable: true,
      data: {
        id: 'n',
        role: 'script' as const,
        title: 'leer_csv',
        inputs: [{ name: 'path', type: 'string', required: true, description: '' }, { name: 'lista', type: 'array', required: false, description: '' }],
        outputs: [{ name: 'gastos', type: 'array', required: false, description: '' }],
        errorPorts: ['path'],
        hasError: true,
        pending: { node: 'otro', port: 'total', type: 'number' },
        accepts: (type: string) => type === 'string',
        onTapPort,
      },
    }
    render(<ReactFlowProvider><WorkflowCanvasNode {...props} /></ReactFlowProvider>)
    fireEvent.click(screen.getByRole('button', { name: /Salida gastos/ }))
    expect(onTapPort).toHaveBeenCalledWith('n', 'gastos', 'output', 'array')
    fireEvent.click(screen.getByRole('button', { name: /Entrada path/ }))
    expect(onTapPort).toHaveBeenLastCalledWith('n', 'path', 'input', 'string')
    expect((screen.getByRole('button', { name: /Entrada lista/ }) as HTMLButtonElement).disabled).toBe(true)
  })
})

describe('WorkflowEditor', () => {
  beforeEach(() => {
    Object.values(service).forEach((value) => { if (typeof value === 'function' && 'mockReset' in value) (value as ReturnType<typeof vi.fn>).mockReset() })
    service.subscribeToWorkflowRuns.mockImplementation(() => Promise.resolve(() => undefined))
  })
  afterEach(cleanup)

  it('marks the validation errors and does not run on Android', async () => {
    service.getWorkflow.mockResolvedValue(detail(false))
    render(<WorkflowEditor library={LIBRARY} name="gastos" palette={PALETTE} paletteLoading={false} onRefreshPalette={() => undefined} onBack={() => undefined} onOpenFile={() => undefined} onOpenChat={() => undefined} />)
    expect(await screen.findByText('1 error(es) de validación')).toBeTruthy()
    expect(screen.getByText(/leer_csv\.path: Es requerida/)).toBeTruthy()
    const run = screen.getByRole('button', { name: /Correr/ }) as HTMLButtonElement
    expect(run.disabled).toBe(true)
    expect(screen.getByText(PALETTE.runUnavailable as string)).toBeTruthy()
  })

  it('sends a tap on «Agregar» to Rust as an operation and draws what comes back', async () => {
    service.getWorkflow.mockResolvedValue(detail(true))
    const added = detail(true)
    added.workflow.nodes.push({ id: 'ia', kind: 'ai', position: { x: 0, y: 0 }, values: {}, ai: { prompt: '', tools: 'none', inputs: [], outputs: [] } })
    added.validation.ports.ia = { inputs: [], outputs: [] }
    service.editWorkflow.mockResolvedValue(added)
    render(<WorkflowEditor library={LIBRARY} name="gastos" palette={PALETTE} paletteLoading={false} onRefreshPalette={() => undefined} onBack={() => undefined} onOpenFile={() => undefined} onOpenChat={() => undefined} />)
    fireEvent.click(await screen.findByRole('button', { name: 'Agregar un nodo IA' }))
    await waitFor(() => expect(service.editWorkflow).toHaveBeenCalledWith(LIBRARY, expect.objectContaining({ name: 'gastos' }), expect.objectContaining({ type: 'addNode', kind: 'ai' })))
    expect(await screen.findByText('Sin guardar')).toBeTruthy()
  })
})
