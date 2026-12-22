import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore, type DragEvent, type KeyboardEvent } from 'react'
import {
  Background,
  Controls,
  ReactFlow,
  ReactFlowProvider,
  applyNodeChanges,
  useReactFlow,
  type Connection,
  type Edge,
  type NodeChange,
} from '@xyflow/react'
import '@xyflow/react/dist/style.css'
import { ArrowLeft, Bot, History, Play, Save, Square, Unplug } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import type { NotiaLibrary } from '../../../types/notia'
import {
  cancelWorkflowRun,
  editWorkflow,
  getWorkflow,
  getWorkflowImage,
  getWorkflowRun,
  runWorkflow,
  saveWorkflow,
  subscribeToWorkflowRuns,
  workflowsErrorMessage,
  answerWorkflowApproval,
} from '../services/workflowsService'
import { getWorkflowChatFocus, setWorkflowChatFocus, subscribeWorkflowChatFocus } from '../services/workflowChatFocus'
import type { ApprovalAnswer, EditOperation, Palette, Position, RunProgress, RunView, WorkflowDetail } from '../types/workflowsTypes'
import { BRANCH_PREFIX, INPUT_NODE, OUTPUT_NODE } from '../types/workflowsTypes'
import { WorkflowCanvasNode, type CanvasNode } from './WorkflowCanvasNode'
import { WorkflowNodeDetail } from './WorkflowNodeDetail'
import { PALETTE_DRAG_TYPE, WorkflowPalette, type PaletteItem } from './WorkflowPalette'
import { WorkflowRunDialog } from './WorkflowRunDialog'
import { WorkflowRunsPanel } from './WorkflowRunsPanel'
import { WorkflowApprovalCard } from './WorkflowApprovalCard'

const NODE_TYPES = { workflow: WorkflowCanvasNode }

interface WorkflowEditorProps {
  library: NotiaLibrary
  name: string
  palette: Palette | null
  paletteLoading: boolean
  onRefreshPalette: () => void
  onBack: () => void
  onOpenFile: (path: string) => void
  onOpenChat: () => void
}

type Side = 'detail' | 'runs' | null

function edgeId(from: { node: string; port: string }, to: { node: string; port: string }): string {
  return `${from.node}:${from.port}->${to.node}:${to.port}`
}

function shortPrompt(prompt: string | undefined): string | undefined {
  const text = (prompt ?? '').replace(/\s+/g, ' ').trim()
  if (!text) return undefined
  return text.length > 80 ? `${text.slice(0, 80)}…` : text
}

function isTyping(target: EventTarget | null): boolean {
  return target instanceof HTMLElement && (target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName))
}

function EditorCanvas({ library, name, palette, paletteLoading, onRefreshPalette, onBack, onOpenFile, onOpenChat }: WorkflowEditorProps) {
  const flow = useReactFlow()
  const canvas = useRef<HTMLDivElement | null>(null)
  const [detail, setDetail] = useState<WorkflowDetail | null>(null)
  const [saved, setSaved] = useState<string>('')
  const [nodes, setNodes] = useState<CanvasNode[]>([])
  const [selectedNode, setSelectedNode] = useState<string | null>(null)
  const [selectedEdge, setSelectedEdge] = useState<string | null>(null)
  const [pending, setPending] = useState<{ node: string; port: string; type: string } | null>(null)
  const [side, setSide] = useState<Side>(null)
  const [toast, setToast] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [run, setRun] = useState<RunProgress | null>(null)
  const [runDialog, setRunDialog] = useState(false)
  const [runError, setRunError] = useState<string | null>(null)
  const [runsRefresh, setRunsRefresh] = useState(0)
  const [thumbnails, setThumbnails] = useState<Record<string, string>>({})
  const queue = useRef<Promise<unknown>>(Promise.resolve())
  const latest = useRef<WorkflowDetail | null>(null)
  latest.current = detail

  const focus = useSyncExternalStore(subscribeWorkflowChatFocus, getWorkflowChatFocus, getWorkflowChatFocus)
  const aiReloads = focus?.name === name && focus.libraryId === library.id ? focus.reloads : 0

  const workflow = detail?.workflow ?? null
  const validation = detail?.validation ?? null
  const dirty = Boolean(workflow) && JSON.stringify(workflow) !== saved

  const load = useCallback(async () => {
    try {
      const loaded = await getWorkflow(library, name)
      setDetail(loaded)
      setSaved(JSON.stringify(loaded.workflow))
    } catch (reason) {
      setToast(workflowsErrorMessage(reason))
    }
  }, [library, name])

  useEffect(() => { void load() }, [load])
  // The side chat talks about this workflow; when the AI saves it, reload.
  useEffect(() => {
    setWorkflowChatFocus({ libraryId: library.id, name })
    return () => setWorkflowChatFocus(null)
  }, [library.id, name])
  useEffect(() => { if (aiReloads > 0) void load() }, [aiReloads, load])

  useEffect(() => {
    if (!toast) return undefined
    const timer = window.setTimeout(() => setToast(null), 6000)
    return () => window.clearTimeout(timer)
  }, [toast])

  // Runs of this workflow, live.
  useEffect(() => {
    let alive = true
    let stop: (() => void) | null = null
    void subscribeToWorkflowRuns(library, (progress) => {
      if (progress.run.workflow !== name) return
      setRun(progress)
      if (progress.run.status !== 'running') setRunsRefresh((value) => value + 1)
    }).then((unsubscribe) => {
      if (alive) stop = unsubscribe
      else unsubscribe()
    })
    return () => {
      alive = false
      stop?.()
    }
  }, [library, name])

  // The thumbnails of the Image nodes that ran.
  useEffect(() => {
    if (!run) return
    for (const node of run.run.nodes) {
      const image = node.outputs?.image as { image?: string } | undefined
      if (node.status !== 'done' || typeof image?.image !== 'string' || thumbnails[node.id]) continue
      const imageId = image.image
      void getWorkflowImage(library, run.run.id, imageId).then((base64) => setThumbnails((current) => ({ ...current, [node.id]: base64 }))).catch(() => undefined)
    }
  }, [library, run, thumbnails])

  /** Applies a gesture: one at a time, on what Rust returned last. */
  const apply = useCallback((operation: EditOperation) => {
    queue.current = queue.current.then(async () => {
      const current = latest.current
      if (!current) return
      try {
        const next = await editWorkflow(library, current.workflow, operation)
        latest.current = next
        setDetail(next)
        if (operation.type === 'removeNode') setSelectedNode(null)
      } catch (reason) {
        setToast(workflowsErrorMessage(reason))
      }
    })
    return queue.current
  }, [library])

  const save = useCallback(async () => {
    await queue.current
    const current = latest.current
    if (!current) return false
    setBusy(true)
    try {
      const next = await saveWorkflow(library, current.workflow)
      setDetail(next)
      setSaved(JSON.stringify(next.workflow))
      setToast(next.validation.valid ? 'Guardado.' : 'Guardado como borrador: tiene errores y no corre hasta corregirlos.')
      return true
    } catch (reason) {
      setToast(workflowsErrorMessage(reason))
      return false
    } finally {
      setBusy(false)
    }
  }, [library])

  const startRun = useCallback(async (inputs: Record<string, string>) => {
    if (dirty && !(await save())) return
    setBusy(true)
    setRunError(null)
    try {
      const runId = await runWorkflow(library, name, inputs)
      setRunDialog(false)
      setThumbnails({})
      setRun(await getWorkflowRun(library, runId).catch(() => null))
    } catch (reason) {
      setRunError(workflowsErrorMessage(reason))
    } finally {
      setBusy(false)
    }
  }, [dirty, library, name, save])

  const answer = useCallback(async (value: ApprovalAnswer) => {
    if (!run?.approval) return
    setBusy(true)
    try {
      await answerWorkflowApproval(library, run.run.id, run.approval.id, value)
    } catch (reason) {
      setToast(workflowsErrorMessage(reason))
    } finally {
      setBusy(false)
    }
  }, [library, run])

  const tapPort = useCallback((node: string, port: string, sideOfPort: 'input' | 'output', type: string) => {
    if (sideOfPort === 'output') {
      setPending((current) => (current?.node === node && current.port === port ? null : { node, port, type }))
      return
    }
    setPending((current) => {
      if (current) void apply({ type: 'connect', from: { node: current.node, port: current.port }, to: { node, port } })
      return null
    })
  }, [apply])

  const accepts = useCallback((inputType: string) => {
    if (!pending || !validation) return true
    return (validation.compatibility[pending.type] ?? []).includes(inputType)
  }, [pending, validation])

  // The canvas nodes, from what Rust returned and the run on screen.
  useEffect(() => {
    if (!workflow || !validation) return
    const errorsOf = (id: string) => validation.errors.filter((issue) => issue.node === id)
    const runOf = (id: string) => run?.run.nodes.find((node) => node.id === id)
    const base = (id: string, position: Position | undefined, role: CanvasNode['data']['role'], title: string, subtitle?: string, note?: string): CanvasNode => ({
      id,
      type: 'workflow',
      position: position ?? { x: 0, y: 0 },
      selected: selectedNode === id,
      data: {
        id,
        role,
        title,
        subtitle,
        note,
        inputs: validation.ports[id]?.inputs ?? [],
        outputs: validation.ports[id]?.outputs ?? [],
        errorPorts: errorsOf(id).map((issue) => issue.port ?? '').filter(Boolean),
        hasError: errorsOf(id).length > 0,
        run: runOf(id),
        pending,
        accepts,
        onTapPort: tapPort,
        thumbnail: thumbnails[id],
      },
    })
    const next: CanvasNode[] = [base(INPUT_NODE, workflow.inputPosition, 'input', 'Entrada')]
    for (const node of workflow.nodes) {
      if (node.kind === 'ai') next.push(base(node.id, node.position, 'ai', `IA · ${node.id}`, shortPrompt(node.ai?.prompt)))
      else if (node.kind === 'image') next.push(base(node.id, node.position, 'image', `Imagen · ${node.id}`, shortPrompt(node.image?.prompt), palette && !palette.image.available ? palette.image.reason : undefined))
      else next.push(base(node.id, node.position, 'script', node.script ?? 'Script', node.id !== node.script ? node.id : undefined))
    }
    next.push(base(OUTPUT_NODE, workflow.outputPosition, 'output', 'Salida'))
    setNodes(next)
  }, [workflow, validation, run, pending, accepts, tapPort, selectedNode, thumbnails, palette])

  const edges = useMemo<Edge[]>(() => {
    if (!workflow) return []
    return workflow.edges.map((edge) => {
      const id = edgeId(edge.from, edge.to)
      const branch = edge.from.port.startsWith(BRANCH_PREFIX) ? edge.from.port.slice(BRANCH_PREFIX.length) : null
      const source = run?.run.nodes.find((node) => node.id === edge.from.node)
      const state = branch && source?.status === 'done' ? (source.branch === branch ? 'chosen' : 'off') : undefined
      return {
        id,
        source: edge.from.node,
        sourceHandle: edge.from.port,
        target: edge.to.node,
        targetHandle: edge.to.port,
        selected: selectedEdge === id,
        className: ['wf-edge', branch ? 'wf-edge--branch' : '', state ? `wf-edge--${state}` : ''].filter(Boolean).join(' '),
        ariaLabel: `Cable de ${edge.from.node}.${edge.from.port} a ${edge.to.node}.${edge.to.port}`,
      }
    })
  }, [workflow, run, selectedEdge])

  const onNodesChange = useCallback((changes: NodeChange<CanvasNode>[]) => {
    setNodes((current) => applyNodeChanges(changes.filter((change) => change.type === 'position' || change.type === 'dimensions'), current))
  }, [])

  const onConnect = useCallback((connection: Connection) => {
    if (!connection.sourceHandle || !connection.targetHandle) return
    void apply({ type: 'connect', from: { node: connection.source, port: connection.sourceHandle }, to: { node: connection.target, port: connection.targetHandle } })
  }, [apply])

  const isValidConnection = useCallback((connection: Connection | Edge) => {
    if (!validation || !connection.sourceHandle || !connection.targetHandle) return false
    const output = validation.ports[connection.source]?.outputs.find((port) => port.name === connection.sourceHandle)
    const input = validation.ports[connection.target]?.inputs.find((port) => port.name === connection.targetHandle)
    return Boolean(output && input && (validation.compatibility[output.type] ?? []).includes(input.type))
  }, [validation])

  const centerPosition = useCallback((): Position => {
    const box = canvas.current?.getBoundingClientRect()
    if (!box) return { x: 0, y: 0 }
    return flow.screenToFlowPosition({ x: box.left + box.width / 2, y: box.top + box.height / 2 })
  }, [flow])

  const addNode = useCallback((item: PaletteItem, position?: Position) => {
    void apply({ type: 'addNode', kind: item.kind, script: item.script, position: position ?? centerPosition() })
  }, [apply, centerPosition])

  const onDrop = useCallback((event: DragEvent<HTMLDivElement>) => {
    const raw = event.dataTransfer.getData(PALETTE_DRAG_TYPE)
    if (!raw) return
    event.preventDefault()
    try {
      addNode(JSON.parse(raw) as PaletteItem, flow.screenToFlowPosition({ x: event.clientX, y: event.clientY }))
    } catch {
      setToast('No se pudo agregar el nodo.')
    }
  }, [addNode, flow])

  const removeSelectedEdge = useCallback(() => {
    const edge = workflow?.edges.find((item) => edgeId(item.from, item.to) === selectedEdge)
    if (edge) void apply({ type: 'disconnect', from: edge.from, to: edge.to })
    setSelectedEdge(null)
  }, [apply, selectedEdge, workflow])

  const onKeyDown = useCallback((event: KeyboardEvent<HTMLDivElement>) => {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
      event.preventDefault()
      void save()
      return
    }
    if (event.key === 'Escape') {
      setPending(null)
      return
    }
    if ((event.key === 'Delete' || event.key === 'Backspace') && !isTyping(event.target)) {
      if (selectedEdge) removeSelectedEdge()
      else if (selectedNode && selectedNode !== INPUT_NODE && selectedNode !== OUTPUT_NODE) void apply({ type: 'removeNode', node: selectedNode })
    }
  }, [apply, removeSelectedEdge, save, selectedEdge, selectedNode])

  const showRun = useCallback((view: RunView) => {
    setThumbnails({})
    setRun({ libraryId: library.id, run: view })
  }, [library.id])

  if (!workflow || !validation) {
    return (
      <div className="wf-editor wf-editor--loading">
        <NotiaButton type="button" variant="ghost" size="sm" onClick={onBack}><ArrowLeft size={15} /> Workflows</NotiaButton>
        <p className="wf-muted" role="status">{toast ?? 'Cargando el workflow…'}</p>
      </div>
    )
  }

  const running = run?.run.status === 'running'
  const canRun = Boolean(palette?.canRun) && validation.valid && !running
  const runHint = !palette?.canRun ? palette?.runUnavailable : !validation.valid ? 'Tiene errores: corregilos para correrlo.' : undefined
  const runNode = selectedNode ? run?.run.nodes.find((node) => node.id === selectedNode) : undefined

  return (
    <div className="wf-editor" onKeyDown={onKeyDown} data-side={side ?? 'none'}>
      <header className="wf-editor__toolbar">
        <NotiaButton type="button" variant="ghost" size="sm" onClick={onBack} aria-label="Volver a la lista de workflows"><ArrowLeft size={15} /> Workflows</NotiaButton>
        <h1 className="wf-editor__name">{workflow.name}</h1>
        <span className="wf-status" data-status={validation.valid ? 'completed' : 'failed'}>{validation.valid ? 'Válido' : `${validation.errors.length} error(es)`}</span>
        {validation.readOnly ? <span className="wf-status" data-status="pending">Solo lectura</span> : null}
        {dirty ? <span className="wf-muted">Sin guardar</span> : null}
        <div className="wf-editor__actions">
          <NotiaButton type="button" variant="secondary" size="sm" onClick={() => { void save() }} disabled={busy || !dirty}><Save size={15} /> Guardar</NotiaButton>
          {running ? (
            <NotiaButton type="button" variant="danger" size="sm" onClick={() => { if (run) void cancelWorkflowRun(library, run.run.id).catch((reason) => setToast(workflowsErrorMessage(reason))) }}><Square size={14} /> Cancelar</NotiaButton>
          ) : (
            <NotiaButton type="button" variant="primary" size="sm" onClick={() => { setRunError(null); setRunDialog(true) }} disabled={!canRun || busy} title={runHint}><Play size={15} /> Correr</NotiaButton>
          )}
          <NotiaButton type="button" variant="secondary" size="sm" onClick={onOpenChat}><Bot size={15} /> Pedirle a la IA</NotiaButton>
          <NotiaButton type="button" variant="ghost" size="sm" onClick={() => setSide(side === 'runs' ? null : 'runs')} aria-pressed={side === 'runs'}><History size={15} /> Historial</NotiaButton>
        </div>
      </header>
      {runHint && !running ? <p className="wf-banner" data-tone="muted">{runHint}</p> : null}
      {validation.errors.length > 0 ? (
        <details className="wf-banner" data-tone="error">
          <summary>{validation.errors.length} error(es) de validación</summary>
          <ul>
            {validation.errors.map((issue, index) => (
              <li key={index}>
                <button type="button" className="wf-link" onClick={() => { if (issue.node) { setSelectedNode(issue.node); setSide('detail') } }}>
                  {issue.node ? `${issue.node}${issue.port ? `.${issue.port}` : ''}: ` : ''}{issue.message}
                </button>
              </li>
            ))}
          </ul>
        </details>
      ) : null}
      {validation.warnings.length > 0 ? <p className="wf-banner" data-tone="warning">{validation.warnings.map((issue) => issue.message).join(' ')}</p> : null}
      {run && run.run.status !== 'running' ? (
        <p className="wf-banner" data-tone={run.run.status === 'completed' ? 'ok' : run.run.status === 'stopped' ? 'warning' : 'error'} role="status">
          {run.run.status === 'completed' ? 'La corrida terminó bien.' : null}
          {run.run.status === 'stopped' ? `Un nodo IA detuvo el workflow: ${run.run.stopReason ?? ''}` : null}
          {run.run.status === 'failed' ? `La corrida falló: ${run.run.error ?? ''}` : null}
          {run.run.status === 'cancelled' ? 'La corrida se canceló.' : null}
          {run.run.output && run.run.status === 'completed' ? <code className="wf-banner__output">{JSON.stringify(run.run.output)}</code> : null}
        </p>
      ) : null}
      {run?.approval ? <WorkflowApprovalCard workflow={workflow.name} approval={run.approval} busy={busy} onAnswer={(value) => { void answer(value) }} /> : null}
      {pending ? (
        <p className="wf-banner" data-tone="info" role="status">
          Salida {pending.node}.{pending.port} marcada: tocá una entrada para conectarla.
          <NotiaButton type="button" variant="ghost" size="sm" onClick={() => setPending(null)}>Soltar</NotiaButton>
        </p>
      ) : null}
      <div className="wf-editor__body">
        <WorkflowPalette palette={palette} loading={paletteLoading} onAdd={(item) => addNode(item)} onRefresh={onRefreshPalette} />
        <div className="wf-canvas" ref={canvas} onDragOver={(event) => { event.preventDefault(); event.dataTransfer.dropEffect = 'copy' }} onDrop={onDrop}>
          <ReactFlow
            nodes={nodes}
            edges={edges}
            nodeTypes={NODE_TYPES}
            onNodesChange={onNodesChange}
            onNodeDragStop={(_, node) => { void apply({ type: 'moveNode', node: node.id, position: node.position }) }}
            onConnect={onConnect}
            isValidConnection={isValidConnection}
            onNodeClick={(_, node) => { setSelectedNode(node.id); setSelectedEdge(null); setSide('detail') }}
            onEdgeClick={(_, edge) => { setSelectedEdge(edge.id); setSelectedNode(null) }}
            onPaneClick={() => { setSelectedEdge(null); setPending(null) }}
            deleteKeyCode={null}
            fitView
            minZoom={0.2}
            proOptions={{ hideAttribution: true }}
          >
            <Background gap={24} />
            <Controls showInteractive={false} />
          </ReactFlow>
          {selectedEdge ? (
            <div className="wf-edge-bar" role="toolbar" aria-label="Cable seleccionado">
              <NotiaButton type="button" variant="danger" size="sm" onClick={removeSelectedEdge}><Unplug size={14} /> Quitar conexión</NotiaButton>
            </div>
          ) : null}
        </div>
        {side === 'detail' && selectedNode ? (
          <WorkflowNodeDetail
            workflow={workflow}
            nodeId={selectedNode}
            validation={validation}
            palette={palette}
            run={runNode}
            onEdit={(operation) => { void apply(operation) }}
            onOpenScript={onOpenFile}
            onClose={() => { setSide(null); setSelectedNode(null) }}
          />
        ) : null}
        {side === 'runs' ? (
          <WorkflowRunsPanel library={library} name={workflow.name} refresh={runsRefresh} selectedId={run?.run.id ?? null} onSelect={showRun} onClose={() => setSide(null)} />
        ) : null}
      </div>
      {runDialog ? <WorkflowRunDialog name={workflow.name} inputs={workflow.inputs} busy={busy} error={runError} onRun={(inputs) => { void startRun(inputs) }} onClose={() => setRunDialog(false)} /> : null}
      {toast ? <div className="wf-toast" role="status">{toast}</div> : null}
    </div>
  )
}

/** El editor de un workflow: lienzo, paleta, detalle del nodo y corridas. */
export function WorkflowEditor(props: WorkflowEditorProps) {
  return (
    <ReactFlowProvider>
      <EditorCanvas {...props} />
    </ReactFlowProvider>
  )
}


