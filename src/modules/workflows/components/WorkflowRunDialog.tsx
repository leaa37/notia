import { useState, type FormEvent } from 'react'
import { Play, X } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import type { PortSpec } from '../types/workflowsTypes'

interface WorkflowRunDialogProps {
  name: string
  inputs: PortSpec[]
  busy: boolean
  error: string | null
  onRun: (inputs: Record<string, string>) => void
  onClose: () => void
}

/**
 * Pide las entradas del workflow antes de correrlo. Cada campo va como texto:
 * Rust lo convierte al tipo de la entrada y avisa si no corresponde.
 */
export function WorkflowRunDialog({ name, inputs, busy, error, onRun, onClose }: WorkflowRunDialogProps) {
  const [values, setValues] = useState<Record<string, string>>({})
  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    onRun(values)
  }
  return (
    <div className="wf-dialog-backdrop" role="presentation" onClick={onClose}>
      <form className="wf-dialog" role="dialog" aria-modal="true" aria-labelledby="wf-run-title" onSubmit={submit} onClick={(event) => event.stopPropagation()}>
        <header className="wf-dialog__header">
          <h2 id="wf-run-title">Correr {name}</h2>
          <NotiaButton type="button" variant="ghost" size="icon" aria-label="Cerrar" onClick={onClose}><X size={16} /></NotiaButton>
        </header>
        {inputs.length === 0 ? <p className="wf-muted">Este workflow no pide entradas.</p> : null}
        {inputs.map((input) => (
          <label key={input.name} className="wf-field">
            <span>{input.name}{input.required ? ' (requerida)' : ''} · {input.type}</span>
            {input.type === 'boolean' ? (
              <select value={values[input.name] ?? ''} onChange={(event) => setValues({ ...values, [input.name]: event.target.value })}>
                <option value="">Sin valor</option>
                <option value="true">Sí</option>
                <option value="false">No</option>
              </select>
            ) : input.type === 'array' || input.type === 'object' ? (
              <textarea rows={3} value={values[input.name] ?? ''} placeholder={input.description || undefined} onChange={(event) => setValues({ ...values, [input.name]: event.target.value })} />
            ) : (
              <input
                inputMode={input.type === 'number' || input.type === 'integer' ? 'decimal' : undefined}
                value={values[input.name] ?? ''}
                placeholder={input.description || undefined}
                onChange={(event) => setValues({ ...values, [input.name]: event.target.value })}
              />
            )}
          </label>
        ))}
        {error ? <p className="wf-error" role="alert">{error}</p> : null}
        <footer className="wf-dialog__footer">
          <NotiaButton type="button" variant="secondary" onClick={onClose}>Cancelar</NotiaButton>
          <NotiaButton type="submit" variant="primary" disabled={busy}><Play size={15} /> Correr</NotiaButton>
        </footer>
      </form>
    </div>
  )
}
