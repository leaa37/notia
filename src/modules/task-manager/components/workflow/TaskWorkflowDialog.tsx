import { useCallback, useEffect, useState } from 'react'
import { NotiaButton } from '../../../../components/common/NotiaButton'
import { useConfirmationEngine } from '../../../../context/confirmation/useConfirmationEngine'
import { readTaskWorkflowView, type TaskBoardExecuteResult, type TaskBoardIntent, type TaskManagerBackendContext } from '../../services/taskManagerService'
import type { TaskItem } from '../../types/taskManagerTypes'
import type { TaskWorkflowView } from '../../types/taskWorkflowTypes'
import { Icon } from '../card/icons'
import { dialogErrorMessage } from '../common/dialogError'
import { DialogHeader, DialogSelect } from '../common/DialogFields'
import { TaskManagerModal } from '../common/TaskManagerModal'
import '../../styles/taskCard.css'
import '../../styles/taskDialogs.css'
import '../../styles/taskWorkflow.css'
import { WorkflowGraph } from './WorkflowGraph'

interface TaskWorkflowDialogProps {
  task: TaskItem
  context: TaskManagerBackendContext
  /** Changes with every reload of the board. */
  generation: number
  onIntent: (intent: TaskBoardIntent) => Promise<TaskBoardExecuteResult>
  /** Opens the templates of the library; absent for who cannot edit them. */
  onManageWorkflows?: () => void
  onClose: () => void
}

const HISTORY_ICON = { complete: 'check', decision: 'workflow', jump: 'move' } as const

/** The workflow of a task: where it is, what can be done next and what was done. Mounted while open. */
export function TaskWorkflowDialog({ task, context, generation, onIntent, onManageWorkflows, onClose }: TaskWorkflowDialogProps) {
  const { confirm } = useConfirmationEngine()
  const [view, setView] = useState<TaskWorkflowView | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [chosen, setChosen] = useState('')
  const [changing, setChanging] = useState(false)
  const taskPath = task.filePath

  useEffect(() => {
    let current = true
    readTaskWorkflowView(context, taskPath)
      .then((next) => {
        if (!current) return
        setView(next)
        setError(null)
      })
      .catch((failure: unknown) => { if (current) setError(dialogErrorMessage(failure, 'No se pudo leer el workflow.')) })
    return () => { current = false }
  }, [context, generation, taskPath])

  const send = useCallback(async (intent: TaskBoardIntent) => {
    setBusy(true)
    setError(null)
    try {
      await onIntent(intent)
      return true
    } catch (failure) {
      setError(dialogErrorMessage(failure, 'No se pudo guardar el workflow.'))
      return false
    } finally {
      setBusy(false)
    }
  }, [onIntent])

  const assign = async (workflowId: string) => {
    if (view && view.status !== 'none') {
      const accepted = await confirm({
        title: workflowId ? 'Cambiar workflow' : 'Quitar workflow',
        message: workflowId
          ? 'La tarea empieza el workflow de nuevo y pierde el historial del actual.'
          : 'La tarea pierde el paso en el que está y su historial.',
        confirmLabel: workflowId ? 'Cambiar' : 'Quitar',
        cancelLabel: 'Cancelar',
        tone: 'danger',
      })
      if (!accepted) return
    }
    if (await send({ kind: 'set-task-workflow', taskPath, workflowId })) {
      setChanging(false)
      setChosen('')
    }
  }

  const goTo = (stepId: string) => {
    if (busy || !stepId) return
    void send({ kind: 'go-to-workflow-step', taskPath, stepId })
  }

  const templates = view?.templates ?? []
  const picker = templates.length ? (
    <div className="twf-assign">
      <DialogSelect
        value={chosen}
        ariaLabel="Workflow"
        options={[{ value: '', label: 'Elegir un workflow…' }, ...templates.map((template) => ({ value: template.id, label: template.name }))]}
        onChange={setChosen}
      />
      <NotiaButton variant="primary" disabled={busy || !chosen} onClick={() => void assign(chosen)}>
        {view?.status === 'none' ? 'Asignar' : 'Cambiar'}
      </NotiaButton>
      {changing ? <NotiaButton onClick={() => setChanging(false)}>Volver</NotiaButton> : null}
    </div>
  ) : null
  const hasTemplate = view !== null && view.nodes.length > 0
  const current = view?.nodes.find((node) => node.status === 'current')

  return (
    <TaskManagerModal open onClose={onClose} size="lg">
      <div className="tmd">
        <DialogHeader title={task.title} subtitle={view?.name ? `Workflow: ${view.name}` : 'Workflow'} onClose={onClose} />
        <div className="tmd-body twf">
          {error ? <p className="tmd-error" role="alert">{error}</p> : null}
          {!view && !error ? <p className="tmd-muted" role="status">Leyendo el workflow…</p> : null}
          {view ? (
            <>
              {view.currentLabel ? (
                <p className="twf-current" data-kind={current?.kind}>
                  <span className="tmd-label">{view.question ? 'Hay que decidir' : 'Paso actual'}</span>
                  <strong>{view.currentLabel}</strong>
                </p>
              ) : null}
              {view.actions.length ? (
                <div className="twf-actions">
                  {view.actions.map((action) => (
                    <button
                      key={action.branch ?? 'complete'}
                      type="button"
                      className={`twf-action${action.branch === null ? ' is-primary' : ''}`}
                      disabled={busy}
                      onClick={() => void send({ kind: 'advance-workflow', taskPath, ...(action.branch === null ? {} : { branch: action.branch }) })}
                    >
                      {action.branch === null ? <Icon name="check" size={14} strokeWidth={2.6} /> : null}
                      {action.label}
                    </button>
                  ))}
                </div>
              ) : null}
              <p className={view.status === 'finished' ? 'twf-done' : view.status === 'missing' || view.status === 'lost' ? 'tmd-notice' : 'tmd-muted'}>
                {view.status === 'finished' ? <Icon name="check" size={14} strokeWidth={2.6} /> : null}
                {view.message}
              </p>
              {view.status === 'none' ? picker : null}
              {view.graph && hasTemplate ? (
                <WorkflowGraph
                  code={view.graph}
                  label={`Diagrama de ${view.name}`}
                  onPickNode={(graphId) => {
                    const node = view.nodes.find((candidate) => candidate.graphId === graphId)
                    if (node && node.status !== 'current') goTo(node.id)
                  }}
                />
              ) : null}
              {hasTemplate ? (
                <DialogSelect
                  value=""
                  ariaLabel="Ir a otro paso"
                  disabled={busy}
                  options={[
                    { value: '', label: 'Ir a otro paso…' },
                    ...view.nodes.filter((node) => node.status !== 'current').map((node) => ({ value: node.id, label: `${node.label} · ${node.actionLabel}` })),
                  ]}
                  onChange={goTo}
                />
              ) : null}
              {view.history.length ? (
                <details className="tmd-details">
                  <summary>Historial ({view.history.length})</summary>
                  <ol className="twf-history">
                    {view.history.map((row, index) => (
                      <li key={`${row.when}-${index}`} data-action={row.action}>
                        <Icon name={HISTORY_ICON[row.action]} size={13} strokeWidth={2.4} />
                        <span className="tmd-grow">
                          <strong>{row.title}</strong>
                          <small>{row.detail}</small>
                        </span>
                        <time>{row.when}</time>
                      </li>
                    ))}
                  </ol>
                </details>
              ) : null}
              {changing || view.status === 'missing' ? picker : null}
            </>
          ) : null}
        </div>
        <footer className="tmd-footer">
          {onManageWorkflows ? <NotiaButton variant="ghost" className="twf-manage" onClick={onManageWorkflows}>Editar workflows</NotiaButton> : null}
          <span className="tmd-grow" />
          {view && view.status !== 'none' ? (
            <>
              <NotiaButton disabled={busy} onClick={() => void assign('')}>Quitar</NotiaButton>
              {view.status !== 'missing' && templates.length && !changing ? <NotiaButton disabled={busy} onClick={() => setChanging(true)}>Cambiar</NotiaButton> : null}
            </>
          ) : null}
          <NotiaButton variant="primary" onClick={onClose}>Listo</NotiaButton>
        </footer>
      </div>
    </TaskManagerModal>
  )
}
