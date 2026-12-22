import { useEffect, useRef, useState } from 'react'
import { ExternalLink, Trash2, X } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import { WorkflowPortsEditor } from './WorkflowPortsEditor'
import type { AiNodeConfig, EditOperation, ImageNodeConfig, NodeRun, Palette, Port, Validation, Workflow } from '../types/workflowsTypes'
import { INPUT_NODE, OUTPUT_NODE } from '../types/workflowsTypes'

interface WorkflowNodeDetailProps {
  workflow: Workflow
  nodeId: string
  validation: Validation
  palette: Palette | null
  run?: NodeRun
  onEdit: (operation: EditOperation) => void
  onOpenScript: (path: string) => void
  onClose: () => void
}

/** Texto de un valor fijo como lo muestra un campo. */
function valueText(value: unknown): string {
  if (value === undefined || value === null) return ''
  if (typeof value === 'string') return value
  return JSON.stringify(value)
}

/** Un campo de texto que manda su valor al soltarlo (o con Enter). */
function CommitField({ label, value, multiline, placeholder, onCommit, describedBy }: { label: string; value: string; multiline?: boolean; placeholder?: string; onCommit: (text: string) => void; describedBy?: string }) {
  const [draft, setDraft] = useState(value)
  useEffect(() => setDraft(value), [value])
  const commit = () => { if (draft !== value) onCommit(draft) }
  return multiline ? (
    <textarea aria-label={label} aria-describedby={describedBy} value={draft} placeholder={placeholder} rows={4} onChange={(event) => setDraft(event.target.value)} onBlur={commit} />
  ) : (
    <input
      aria-label={label}
      aria-describedby={describedBy}
      value={draft}
      placeholder={placeholder}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={commit}
      onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); commit() } }}
    />
  )
}

function ValueField({ nodeId, port, value, wired, onEdit }: { nodeId: string; port: Port; value: unknown; wired: boolean; onEdit: (operation: EditOperation) => void }) {
  const label = `${port.name}${port.required ? ' (requerida)' : ''} · ${port.type}`
  if (wired) return <p className="wf-field__wired">{label}: llega por cable.</p>
  if (port.type === 'image') return <p className="wf-field__wired">{label}: conectale un cable con una imagen.</p>
  const set = (text: string) => onEdit({ type: 'setValue', node: nodeId, port: port.name, text })
  return (
    <label className="wf-field">
      <span>{label}</span>
      {port.type === 'boolean' ? (
        <select value={value === true ? 'true' : value === false ? 'false' : ''} onChange={(event) => set(event.target.value)}>
          <option value="">Sin valor</option>
          <option value="true">Sí</option>
          <option value="false">No</option>
        </select>
      ) : (
        <CommitField label={port.name} value={valueText(value)} multiline={port.type === 'array' || port.type === 'object'} placeholder={port.description || undefined} onCommit={set} />
      )}
    </label>
  )
}

/** Inserta `{{entrada}}` donde está el cursor, sin depender del teclado físico. */
function PromptField({ label, prompt, inputs, onCommit }: { label: string; prompt: string; inputs: string[]; onCommit: (prompt: string) => void }) {
  const [draft, setDraft] = useState(prompt)
  const area = useRef<HTMLTextAreaElement | null>(null)
  useEffect(() => setDraft(prompt), [prompt])
  const insert = (name: string) => {
    const element = area.current
    const marker = `{{${name}}}`
    const start = element?.selectionStart ?? draft.length
    const end = element?.selectionEnd ?? draft.length
    const next = `${draft.slice(0, start)}${marker}${draft.slice(end)}`
    setDraft(next)
    onCommit(next)
  }
  return (
    <div className="wf-field">
      <span>{label}</span>
      <textarea ref={area} aria-label={label} value={draft} rows={6} onChange={(event) => setDraft(event.target.value)} onBlur={() => { if (draft !== prompt) onCommit(draft) }} />
      {inputs.length > 0 ? (
        <div className="wf-chips" aria-label="Insertar una entrada en el prompt">
          {inputs.map((name) => (
            <button key={name} type="button" className="wf-chip" onClick={() => insert(name)}>{`{{${name}}}`}</button>
          ))}
        </div>
      ) : null}
    </div>
  )
}

function TimeoutField({ nodeId, seconds, onEdit }: { nodeId: string; seconds?: number; onEdit: (operation: EditOperation) => void }) {
  return (
    <label className="wf-field">
      <span>Tiempo máximo (segundos)</span>
      <CommitField
        label="Tiempo máximo en segundos"
        value={seconds ? String(seconds) : ''}
        placeholder="Por defecto"
        onCommit={(text) => {
          const parsed = Number.parseInt(text, 10)
          onEdit({ type: 'setTimeout', node: nodeId, seconds: Number.isFinite(parsed) && parsed > 0 ? parsed : null })
        }}
      />
    </label>
  )
}

function AiDetail({ nodeId, config, palette, onEdit }: { nodeId: string; config: AiNodeConfig; palette: Palette | null; onEdit: (operation: EditOperation) => void }) {
  const set = (patch: Partial<AiNodeConfig>) => onEdit({ type: 'setAi', node: nodeId, config: { ...config, ...patch } })
  const branches = config.branches ?? []
  return (
    <>
      <PromptField label="Prompt del nodo" prompt={config.prompt} inputs={config.inputs.map((port) => port.name)} onCommit={(prompt) => set({ prompt })} />
      <label className="wf-field">
        <span>Agente</span>
        <select value={config.agent ?? ''} onChange={(event) => set({ agent: event.target.value || undefined })}>
          <option value="">default.md</option>
          {(palette?.agents ?? []).map((agent) => <option key={agent} value={agent}>{agent}</option>)}
        </select>
      </label>
      <label className="wf-field">
        <span>Herramientas</span>
        <select value={config.tools} onChange={(event) => set({ tools: event.target.value as AiNodeConfig['tools'] })}>
          {(palette?.toolModes ?? []).map((mode) => <option key={mode.id} value={mode.id}>{mode.label}</option>)}
        </select>
      </label>
      <WorkflowPortsEditor label="Entradas" ports={config.inputs} types={palette?.types ?? ['string']} withRequired onChange={(inputs) => set({ inputs })} />
      <WorkflowPortsEditor label="Salidas" ports={config.outputs} types={palette?.types ?? ['string']} withRequired={false} onChange={(outputs) => set({ outputs })} />
      <fieldset className="wf-ports-editor">
        <legend>Ramas</legend>
        <p className="wf-muted">Con dos o más, el nodo elige por cuál sigue el workflow.</p>
        <CommitField label="Ramas separadas por comas" value={branches.join(', ')} placeholder="normal, revisar" onCommit={(text) => set({ branches: text.split(',').map((branch) => branch.trim()).filter(Boolean) })} />
      </fieldset>
    </>
  )
}

function ImageDetail({ nodeId, config, palette, onEdit }: { nodeId: string; config: ImageNodeConfig; palette: Palette | null; onEdit: (operation: EditOperation) => void }) {
  const set = (patch: Partial<ImageNodeConfig>) => onEdit({ type: 'setImage', node: nodeId, config: { ...config, ...patch } })
  const ownInputs = (config.inputs ?? []).map((port) => port.name)
  return (
    <>
      {palette && !palette.image.available ? <p className="wf-warning">{palette.image.reason}</p> : null}
      <PromptField label="Prompt de la imagen" prompt={config.prompt} inputs={ownInputs} onCommit={(prompt) => set({ prompt })} />
      <div className="wf-field">
        <span>Proporción</span>
        <div className="wf-chips" role="group" aria-label="Proporción">
          {(palette?.aspects ?? []).map((aspect) => (
            <button key={aspect} type="button" className="wf-chip" aria-pressed={config.aspect === aspect} onClick={() => set({ aspect, width: undefined, height: undefined })}>{aspect}</button>
          ))}
        </div>
      </div>
      <label className="wf-field">
        <span>Guardar una copia en (carpeta de la biblioteca)</span>
        <CommitField label="Carpeta donde guardar la imagen" value={config.saveTo ?? ''} placeholder="Sin copia" onCommit={(text) => set({ saveTo: text.trim() || undefined })} />
      </label>
      <WorkflowPortsEditor label="Entradas para el prompt" ports={config.inputs ?? []} types={['string', 'number', 'integer']} withRequired onChange={(inputs) => set({ inputs })} />
    </>
  )
}

/** El panel de un nodo: lateral en una ventana ancha, hoja inferior en el teléfono. */
export function WorkflowNodeDetail({ workflow, nodeId, validation, palette, run, onEdit, onOpenScript, onClose }: WorkflowNodeDetailProps) {
  const isFixed = nodeId === INPUT_NODE || nodeId === OUTPUT_NODE
  const node = workflow.nodes.find((item) => item.id === nodeId)
  const ports = validation.ports[nodeId]
  const issues = validation.errors.filter((issue) => issue.node === nodeId)
  const script = node?.script ? palette?.scripts.find((item) => item.name === node.script) : undefined
  const wired = (port: string) => workflow.edges.some((edge) => edge.to.node === nodeId && edge.to.port === port)
  const title = nodeId === INPUT_NODE ? 'Entrada del workflow' : nodeId === OUTPUT_NODE ? 'Salida del workflow' : node?.kind === 'ai' ? `Nodo IA · ${nodeId}` : node?.kind === 'image' ? `Nodo Imagen · ${nodeId}` : `${node?.script ?? 'Script'} · ${nodeId}`

  return (
    <aside className="wf-detail" aria-label={`Detalle de ${title}`}>
      <header className="wf-detail__header">
        <h2>{title}</h2>
        <NotiaButton type="button" variant="ghost" size="icon" aria-label="Cerrar el detalle" onClick={onClose}><X size={16} /></NotiaButton>
      </header>
      <div className="wf-detail__body">
        {issues.length > 0 ? (
          <ul className="wf-issues" role="alert">
            {issues.map((issue, index) => <li key={index}>{issue.port ? `${issue.port}: ` : ''}{issue.message}</li>)}
          </ul>
        ) : null}
        {nodeId === INPUT_NODE ? (
          <WorkflowPortsEditor label="Entradas del workflow" ports={workflow.inputs} types={palette?.types ?? ['string']} withRequired onChange={(next) => onEdit({ type: 'setPorts', node: INPUT_NODE, ports: next })} />
        ) : null}
        {nodeId === OUTPUT_NODE ? (
          <WorkflowPortsEditor label="Salidas del workflow" ports={workflow.outputs} types={palette?.types ?? ['string']} withRequired={false} onChange={(next) => onEdit({ type: 'setPorts', node: OUTPUT_NODE, ports: next })} />
        ) : null}
        {node?.kind === 'script' ? (
          <>
            {script?.description ? <p className="wf-muted">{script.description}</p> : null}
            {(ports?.inputs ?? []).filter((port) => port.type !== 'control').map((port) => (
              <ValueField key={port.name} nodeId={nodeId} port={port} value={node.values[port.name]} wired={wired(port.name)} onEdit={onEdit} />
            ))}
          </>
        ) : null}
        {node?.kind === 'ai' && node.ai ? <AiDetail nodeId={nodeId} config={node.ai} palette={palette} onEdit={onEdit} /> : null}
        {node?.kind === 'image' ? (
          <>
            <ImageDetail nodeId={nodeId} config={node.image ?? { prompt: '' }} palette={palette} onEdit={onEdit} />
            {(ports?.inputs ?? []).filter((port) => port.name === 'seed').map((port) => (
              <ValueField key={port.name} nodeId={nodeId} port={port} value={node.values[port.name]} wired={wired(port.name)} onEdit={onEdit} />
            ))}
          </>
        ) : null}
        {node && node.kind !== 'image' ? <TimeoutField nodeId={nodeId} seconds={node.timeoutSeconds} onEdit={onEdit} /> : null}
        {run ? (
          <section className="wf-run-output" aria-label="Lo que dio en la última corrida">
            <h3>Última corrida: {run.status}</h3>
            {run.branch ? <p>Eligió la rama {run.branch}.</p> : null}
            {run.stopped ? <p>Detuvo el workflow: {run.stopped}</p> : null}
            {run.skipped ? <p>{run.skipped}</p> : null}
            {run.error ? <p className="wf-error">{run.error}</p> : null}
            {run.outputs ? <pre>{JSON.stringify(run.outputs, null, 2)}</pre> : null}
          </section>
        ) : null}
      </div>
      {!isFixed ? (
        <footer className="wf-detail__footer">
          {node?.script ? (
            <NotiaButton type="button" variant="secondary" size="sm" onClick={() => onOpenScript(`.agent/scripts/${node.script}.py`)}>
              <ExternalLink size={14} /> Abrir script
            </NotiaButton>
          ) : null}
          <NotiaButton type="button" variant="danger" size="sm" onClick={() => onEdit({ type: 'removeNode', node: nodeId })}>
            <Trash2 size={14} /> Quitar nodo
          </NotiaButton>
        </footer>
      ) : null}
    </aside>
  )
}
