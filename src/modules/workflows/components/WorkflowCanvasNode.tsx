import { memo } from 'react'
import { Handle, Position, type NodeProps, type Node } from '@xyflow/react'
import { Bot, FileCode2, Image as ImageIcon, LogIn, LogOut } from 'lucide-react'
import type { NodeRun, Port } from '../types/workflowsTypes'

export interface CanvasNodeData extends Record<string, unknown> {
  id: string
  /** `script`, `ai`, `image`, `input` u `output`. */
  role: 'script' | 'ai' | 'image' | 'input' | 'output'
  title: string
  subtitle?: string
  note?: string
  inputs: Port[]
  outputs: Port[]
  /** Los puertos con un error de validación. */
  errorPorts: string[]
  hasError: boolean
  run?: NodeRun
  /** La salida que la persona tocó para conectar, y si cada entrada la acepta. */
  pending: { node: string; port: string; type: string } | null
  accepts: (inputType: string) => boolean
  onTapPort: (node: string, port: string, side: 'input' | 'output', type: string) => void
  thumbnail?: string
}

export type CanvasNode = Node<CanvasNodeData, 'workflow'>

const ICONS = { script: FileCode2, ai: Bot, image: ImageIcon, input: LogIn, output: LogOut }

function portLabel(port: Port): string {
  if (port.name === '$run') return 'Correr si…'
  if (port.name.startsWith('$branch:')) return `Rama ${port.name.slice('$branch:'.length)}`
  return port.name
}

function WorkflowCanvasNodeComponent({ data, selected }: NodeProps<CanvasNode>) {
  const Icon = ICONS[data.role]
  const status = data.run?.status
  const pendingHere = data.pending?.node === data.id
  return (
    <div
      className="wf-node"
      data-role={data.role}
      data-status={status ?? 'idle'}
      data-selected={selected}
      data-error={data.hasError}
      aria-label={`${data.title}${status ? ` · ${status}` : ''}`}
    >
      <header className="wf-node__header">
        <Icon size={15} aria-hidden="true" />
        <span className="wf-node__title">{data.title}</span>
        {data.run?.branch ? <span className="wf-node__branch">Rama {data.run.branch}</span> : null}
      </header>
      {data.subtitle ? <p className="wf-node__subtitle">{data.subtitle}</p> : null}
      {data.note ? <p className="wf-node__note">{data.note}</p> : null}
      <div className="wf-node__ports">
        <ul className="wf-node__inputs">
          {data.inputs.map((port) => {
            const dimmed = Boolean(data.pending) && !pendingHere && !data.accepts(port.type)
            return (
              <li key={port.name} className="wf-port" data-side="input" data-type={port.type} data-error={data.errorPorts.includes(port.name)} data-dimmed={dimmed}>
                <Handle type="target" position={Position.Left} id={port.name} className="wf-handle" isConnectable={!dimmed} />
                <button
                  type="button"
                  className="wf-port__button nodrag"
                  disabled={dimmed}
                  aria-label={`Entrada ${portLabel(port)} (${port.type})${port.required ? ', requerida' : ''}`}
                  onClick={(event) => { event.stopPropagation(); data.onTapPort(data.id, port.name, 'input', port.type) }}
                >
                  {port.type === 'image' ? <ImageIcon size={11} aria-hidden="true" /> : null}
                  <span>{portLabel(port)}{port.required ? '*' : ''}</span>
                  <small>{port.type === 'control' ? '' : port.type}</small>
                </button>
              </li>
            )
          })}
        </ul>
        <ul className="wf-node__outputs">
          {data.outputs.map((port) => {
            const marked = pendingHere && data.pending?.port === port.name
            return (
              <li key={port.name} className="wf-port" data-side="output" data-type={port.type} data-marked={marked} data-branch-chosen={data.run?.branch && port.name === `$branch:${data.run.branch}` ? 'true' : undefined}>
                <button
                  type="button"
                  className="wf-port__button nodrag"
                  aria-pressed={marked}
                  aria-label={`Salida ${portLabel(port)} (${port.type}). Tocala y después una entrada para conectar.`}
                  onClick={(event) => { event.stopPropagation(); data.onTapPort(data.id, port.name, 'output', port.type) }}
                >
                  <small>{port.type === 'control' ? '' : port.type}</small>
                  <span>{portLabel(port)}</span>
                  {port.type === 'image' ? <ImageIcon size={11} aria-hidden="true" /> : null}
                </button>
                <Handle type="source" position={Position.Right} id={port.name} className="wf-handle" />
              </li>
            )
          })}
        </ul>
      </div>
      {data.thumbnail ? <img className="wf-node__thumbnail" src={`data:image/png;base64,${data.thumbnail}`} alt="Imagen generada por el nodo" /> : null}
      {data.run?.error ? <p className="wf-node__error">{data.run.error}</p> : null}
      {data.run?.stopped ? <p className="wf-node__note">Detuvo el workflow: {data.run.stopped}</p> : null}
    </div>
  )
}

export const WorkflowCanvasNode = memo(WorkflowCanvasNodeComponent)
