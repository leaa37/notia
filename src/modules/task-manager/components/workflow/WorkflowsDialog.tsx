import { useState } from 'react'
import { NotiaButton } from '../../../../components/common/NotiaButton'
import { useConfirmationEngine } from '../../../../context/confirmation/useConfirmationEngine'
import type { TaskBoardExecuteResult, TaskBoardIntent, TaskManagerBackendContext } from '../../services/taskManagerService'
import type { TaskItem } from '../../types/taskManagerTypes'
import type { TaskWorkflow } from '../../types/taskWorkflowTypes'
import { Icon } from '../card/icons'
import { dialogErrorMessage } from '../common/dialogError'
import { DialogHeader } from '../common/DialogFields'
import { TaskManagerModal } from '../common/TaskManagerModal'
import '../../styles/taskDialogs.css'
import '../../styles/taskWorkflow.css'
import { WorkflowEditor } from './WorkflowEditor'
import { EMPTY_WORKFLOW } from './workflowDraft'

interface WorkflowsDialogProps {
  workflows: TaskWorkflow[]
  tasks: TaskItem[]
  context: TaskManagerBackendContext
  onIntent: (intent: TaskBoardIntent) => Promise<TaskBoardExecuteResult>
  onClose: () => void
}

/** Templates of the library: create, edit and delete them. Mounted while open. */
export function WorkflowsDialog({ workflows, tasks, context, onIntent, onClose }: WorkflowsDialogProps) {
  const { confirm } = useConfirmationEngine()
  const [editing, setEditing] = useState<TaskWorkflow | null>(null)
  const [error, setError] = useState<string | null>(null)

  const remove = async (workflow: TaskWorkflow) => {
    const uses = tasks.filter((task) => task.workflow?.workflowId === workflow.id).length
    const accepted = await confirm({
      title: 'Eliminar workflow',
      message: uses
        ? `«${workflow.name}» lo ${uses === 1 ? 'usa 1 tarea: va a quedar' : `usan ${uses} tareas: van a quedar`} sin diagrama hasta que ${uses === 1 ? 'elija' : 'elijan'} otro.`
        : `¿Eliminar «${workflow.name}»? Ninguna tarea lo usa.`,
      confirmLabel: 'Eliminar',
      cancelLabel: 'Cancelar',
      tone: 'danger',
    })
    if (!accepted) return
    setError(null)
    try {
      await onIntent({ kind: 'delete-workflow', workflowId: workflow.id })
    } catch (failure) {
      setError(dialogErrorMessage(failure, 'No se pudo eliminar el workflow.'))
    }
  }

  return (
    <TaskManagerModal open onClose={editing ? () => undefined : onClose} size={editing ? 'xl' : 'md'} fill={Boolean(editing)}>
      <div className="tmd">
        <DialogHeader
          title={editing ? (editing.id ? 'Editar workflow' : 'Nuevo workflow') : 'Workflows'}
          subtitle={editing ? undefined : 'Pasos que puede seguir una tarea. Los usan todos los tableros.'}
          onClose={editing ? () => setEditing(null) : onClose}
        />
        {editing ? (
          <WorkflowEditor
            workflow={editing}
            context={context}
            onSave={async (workflow) => {
              await onIntent({ kind: 'save-workflow', workflow })
              setEditing(null)
            }}
            onCancel={() => setEditing(null)}
          />
        ) : (
          <>
            <div className="tmd-body">
              {error ? <p className="tmd-error" role="alert">{error}</p> : null}
              {workflows.length ? (
                <ul className="tmd-list">
                  {workflows.map((workflow) => (
                    <li key={workflow.id}>
                      <Icon name="workflow" size={15} />
                      <button type="button" className="twf-open tmd-grow" onClick={() => setEditing(workflow)}>
                        <strong className="tm-ellipsis">{workflow.name}</strong>
                        <small>{workflow.nodes.length === 1 ? '1 paso' : `${workflow.nodes.length} pasos`}</small>
                      </button>
                      <button type="button" className="tmd-icon-button" aria-label={`Editar ${workflow.name}`} onClick={() => setEditing(workflow)}>
                        <Icon name="pencil" size={15} />
                      </button>
                      <button type="button" className="tmd-icon-button is-danger" aria-label={`Eliminar ${workflow.name}`} onClick={() => void remove(workflow)}>
                        <Icon name="trash" size={15} />
                      </button>
                    </li>
                  ))}
                </ul>
              ) : <p className="tmd-muted">Todavía no hay workflows.</p>}
            </div>
            <footer className="tmd-footer">
              <NotiaButton onClick={onClose}>Cerrar</NotiaButton>
              <NotiaButton variant="primary" onClick={() => setEditing(EMPTY_WORKFLOW)}>Nuevo workflow</NotiaButton>
            </footer>
          </>
        )}
      </div>
    </TaskManagerModal>
  )
}
