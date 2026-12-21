import { useEffect, useMemo, useState } from 'react'
import { NotiaButton } from '../../../../components/common/NotiaButton'
import { readTaskWorkflowPreview, type TaskManagerBackendContext } from '../../services/taskManagerService'
import type { TaskWorkflow, TaskWorkflowNode, TaskWorkflowNodeKind, TaskWorkflowPreview } from '../../types/taskWorkflowTypes'
import { Icon } from '../card/icons'
import { dialogErrorMessage } from '../common/dialogError'
import { DialogField, DialogSelect, type DialogOption } from '../common/DialogFields'
import { WorkflowGraph } from './WorkflowGraph'
import { addNode, moveNode, removeNode, setNodeKind, updateNode } from './workflowDraft'

interface WorkflowEditorProps {
  workflow: TaskWorkflow
  context: TaskManagerBackendContext
  onSave: (workflow: TaskWorkflow) => Promise<void>
  onCancel: () => void
}

const PREVIEW_DELAY_MS = 250
const END = ''
const KIND_OPTIONS: DialogOption[] = [
  { value: 'step', label: 'Paso' },
  { value: 'decision', label: 'Decisión' },
]

/** Edits a template with plain controls; Rust says what is missing and draws it. */
export function WorkflowEditor({ workflow, context, onSave, onCancel }: WorkflowEditorProps) {
  const [draft, setDraft] = useState(workflow)
  const [preview, setPreview] = useState<TaskWorkflowPreview | null>(null)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    let current = true
    const timer = window.setTimeout(() => {
      readTaskWorkflowPreview(context, draft)
        .then((next) => { if (current) setPreview(next) })
        .catch((failure: unknown) => { if (current) setError(dialogErrorMessage(failure, 'No se pudo revisar el workflow.')) })
    }, PREVIEW_DELAY_MS)
    return () => {
      current = false
      window.clearTimeout(timer)
    }
  }, [context, draft])

  const targets = useMemo<DialogOption[]>(() => [
    { value: END, label: 'Fin del workflow' },
    ...draft.nodes.map((node, index) => ({ value: node.id, label: node.label.trim() || `Paso ${index + 1}` })),
  ], [draft.nodes])
  const startId = draft.start || draft.nodes[0]?.id

  const save = async () => {
    setSaving(true)
    setError(null)
    try {
      await onSave(draft)
    } catch (failure) {
      setError(dialogErrorMessage(failure, 'No se pudo guardar el workflow.'))
      setSaving(false)
    }
  }

  const node = (item: TaskWorkflowNode, index: number) => {
    const name = item.label.trim() || `Paso ${index + 1}`
    const change = (values: Partial<TaskWorkflowNode>) => setDraft((current) => updateNode(current, item.id, values))
    const branches = item.branches ?? []
    return (
      <li key={item.id} className="twe-node" data-kind={item.type}>
        <div className="twe-node-head">
          <span className="twe-number">{index + 1}</span>
          <DialogSelect
            value={item.type}
            ariaLabel={`Tipo del paso ${index + 1}`}
            options={KIND_OPTIONS}
            onChange={(kind) => setDraft((current) => setNodeKind(current, item.id, kind as TaskWorkflowNodeKind))}
          />
          <label className="twe-start">
            <input type="radio" name="twe-start" checked={startId === item.id} onChange={() => setDraft((current) => ({ ...current, start: item.id }))} />
            Inicio
          </label>
          <span className="tmd-grow" />
          <button type="button" className="tmd-icon-button" aria-label={`Subir ${name}`} disabled={index === 0} onClick={() => setDraft((current) => moveNode(current, index, -1))}>
            <Icon name="arrowUp" size={15} />
          </button>
          <button type="button" className="tmd-icon-button" aria-label={`Bajar ${name}`} disabled={index === draft.nodes.length - 1} onClick={() => setDraft((current) => moveNode(current, index, 1))}>
            <Icon name="arrowDown" size={15} />
          </button>
          <button type="button" className="tmd-icon-button is-danger" aria-label={`Eliminar ${name}`} onClick={() => setDraft((current) => removeNode(current, item.id))}>
            <Icon name="trash" size={15} />
          </button>
        </div>
        <input
          className="tmd-input"
          value={item.label}
          aria-label={`Texto del paso ${index + 1}`}
          placeholder={item.type === 'decision' ? '¿Qué hay que decidir?' : '¿Qué se hace en este paso?'}
          onChange={(event) => change({ label: event.target.value })}
        />
        {item.type === 'step' ? (
          <div className="twe-link">
            <span className="tmd-label">Sigue en</span>
            <DialogSelect
              value={item.next ?? END}
              ariaLabel={`Después de ${name}`}
              options={targets.filter((target) => target.value !== item.id)}
              onChange={(next) => change({ next: next || null })}
            />
          </div>
        ) : (
          <>
            {branches.map((branch, branchIndex) => {
              const changeBranch = (values: Partial<typeof branch>) => change({
                branches: branches.map((candidate, position) => (position === branchIndex ? { ...candidate, ...values } : candidate)),
              })
              return (
                <div key={branchIndex} className="twe-branch">
                  <input
                    className="tmd-input"
                    value={branch.label}
                    aria-label={`Rama ${branchIndex + 1} de ${name}`}
                    placeholder="Respuesta"
                    onChange={(event) => changeBranch({ label: event.target.value })}
                  />
                  <Icon name="move" size={14} />
                  <DialogSelect
                    value={branch.next ?? END}
                    ariaLabel={`Adónde va la rama ${branchIndex + 1} de ${name}`}
                    options={targets}
                    onChange={(next) => changeBranch({ next: next || null })}
                  />
                  <button
                    type="button"
                    className="tmd-icon-button is-danger"
                    aria-label={`Quitar la rama ${branchIndex + 1} de ${name}`}
                    onClick={() => change({ branches: branches.filter((_, position) => position !== branchIndex) })}
                  >
                    <Icon name="x" size={14} />
                  </button>
                </div>
              )
            })}
            <button type="button" className="twe-add is-small" onClick={() => change({ branches: [...branches, { label: '', next: null }] })}>
              <Icon name="plus" size={13} />
              Agregar rama
            </button>
          </>
        )}
      </li>
    )
  }

  const problems = preview?.problems ?? []
  return (
    <>
      <div className="tmd-body twe">
        <div className="twe-form">
          <DialogField label="Nombre">
            <input className="tmd-input" value={draft.name} placeholder="Ciclo de vida de un ticket" onChange={(event) => setDraft((current) => ({ ...current, name: event.target.value }))} />
          </DialogField>
          <ol className="twe-nodes">{draft.nodes.map(node)}</ol>
          <div className="twe-adds">
            <button type="button" className="twe-add" onClick={() => setDraft((current) => addNode(current, 'step'))}>
              <Icon name="plus" size={14} />
              Agregar paso
            </button>
            <button type="button" className="twe-add" onClick={() => setDraft((current) => addNode(current, 'decision'))}>
              <Icon name="plus" size={14} />
              Agregar decisión
            </button>
          </div>
        </div>
        <aside className="twe-preview" aria-label="Vista previa">
          {problems.length ? (
            <ul className="tmd-plain twe-problems" role="status">
              {problems.map((problem) => <li key={problem}>{problem}</li>)}
            </ul>
          ) : null}
          {draft.nodes.length && preview?.graph ? <WorkflowGraph code={preview.graph} label="Diagrama del workflow" /> : null}
        </aside>
      </div>
      {error ? <p className="tmd-error tmd-error--bar" role="alert">{error}</p> : null}
      <footer className="tmd-footer">
        <NotiaButton onClick={onCancel} disabled={saving}>Cancelar</NotiaButton>
        <NotiaButton variant="primary" onClick={() => void save()} disabled={saving || !preview || problems.length > 0}>
          {saving ? 'Guardando…' : 'Guardar workflow'}
        </NotiaButton>
      </footer>
    </>
  )
}
