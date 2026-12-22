import { useEffect, useState } from 'react'
import { Plus, Trash2 } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import type { PortSpec, PortType } from '../types/workflowsTypes'

interface WorkflowPortsEditorProps {
  label: string
  ports: PortSpec[]
  types: PortType[]
  /** Las salidas no son requeridas: sin la casilla. */
  withRequired: boolean
  onChange: (ports: PortSpec[]) => void
}

/**
 * Lista editable de entradas o salidas. Guarda lo que se escribe como
 * borrador y manda la lista al soltar el campo; Rust valida los nombres.
 */
export function WorkflowPortsEditor({ label, ports, types, withRequired, onChange }: WorkflowPortsEditorProps) {
  const [draft, setDraft] = useState(ports)
  useEffect(() => setDraft(ports), [ports])

  const update = (index: number, patch: Partial<PortSpec>, commit: boolean) => {
    const next = draft.map((port, position) => (position === index ? { ...port, ...patch } : port))
    setDraft(next)
    if (commit) onChange(next)
  }

  return (
    <fieldset className="wf-ports-editor">
      <legend>{label}</legend>
      {draft.length === 0 ? <p className="wf-muted">Ninguna todavía.</p> : null}
      {draft.map((port, index) => (
        <div key={index} className="wf-ports-editor__row">
          <input
            aria-label={`Nombre de ${label.toLowerCase()} ${index + 1}`}
            value={port.name}
            onChange={(event) => update(index, { name: event.target.value }, false)}
            onBlur={() => onChange(draft)}
          />
          <select aria-label={`Tipo de ${port.name || `la fila ${index + 1}`}`} value={port.type} onChange={(event) => update(index, { type: event.target.value as PortType }, true)}>
            {types.map((type) => <option key={type} value={type}>{type}</option>)}
          </select>
          {withRequired ? (
            <label className="wf-check">
              <input type="checkbox" checked={Boolean(port.required)} onChange={(event) => update(index, { required: event.target.checked }, true)} />
              Requerida
            </label>
          ) : null}
          <input
            className="wf-ports-editor__description"
            aria-label={`Descripción de ${port.name || `la fila ${index + 1}`}`}
            placeholder="Descripción"
            value={port.description ?? ''}
            onChange={(event) => update(index, { description: event.target.value }, false)}
            onBlur={() => onChange(draft)}
          />
          <NotiaButton type="button" variant="ghost" size="icon" aria-label={`Quitar ${port.name || `la fila ${index + 1}`}`} onClick={() => onChange(draft.filter((_, position) => position !== index))}>
            <Trash2 size={15} />
          </NotiaButton>
        </div>
      ))}
      <NotiaButton type="button" variant="secondary" size="sm" onClick={() => onChange([...draft, { name: `campo_${draft.length + 1}`, type: 'string' }])}>
        <Plus size={14} /> Agregar
      </NotiaButton>
    </fieldset>
  )
}
