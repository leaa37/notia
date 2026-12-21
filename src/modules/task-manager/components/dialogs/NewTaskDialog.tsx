import { useState, type FormEvent } from 'react'
import { NotiaButton } from '../../../../components/common/NotiaButton'
import type { TaskBoardExecuteResult, TaskBoardIntent } from '../../services/taskManagerService'
import type { TaskStateColumn } from '../../types/taskBoardTypes'
import type { Board, NewTaskPreset, TaskItem, TaskPriority, TaskState } from '../../types/taskManagerTypes'
import type { TaskWorkflow } from '../../types/taskWorkflowTypes'
import { isClosed, PRIORITY_OPTIONS } from '../card/taskDisplay'
import { dialogErrorMessage } from '../common/dialogError'
import { DialogField, DialogHeader, DialogSelect } from '../common/DialogFields'
import { TaskManagerModal } from '../common/TaskManagerModal'
import '../../styles/taskDialogs.css'

interface NewTaskDialogProps {
  preset: NewTaskPreset
  boards: Board[]
  columns: TaskStateColumn[]
  tasks: TaskItem[]
  workflows: TaskWorkflow[]
  onSubmit: (intent: TaskBoardIntent) => Promise<TaskBoardExecuteResult>
  onClose: () => void
}

const NONE = ''

/** «Nueva tarea», with the fields of the Obsidian plugin. Mounted while open. */
export function NewTaskDialog({ preset, boards, columns, tasks, workflows, onSubmit, onClose }: NewTaskDialogProps) {
  const [title, setTitle] = useState('')
  const [detail, setDetail] = useState('')
  const [boardName, setBoardName] = useState(preset.board)
  const [state, setState] = useState<TaskState>(preset.state ?? 'Pendiente')
  const [priority, setPriority] = useState<TaskPriority>('Media')
  const [estimate, setEstimate] = useState('')
  const [parentPath, setParentPath] = useState(preset.parentPath ?? NONE)
  const [project, setProject] = useState(NONE)
  const [workflowId, setWorkflowId] = useState(NONE)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const board = boards.find((candidate) => candidate.name === boardName)
  const parents = tasks.filter((task) => task.board === boardName && !task.parentPath && !isClosed(task))
  const canCreate = title.trim().length > 0 && !saving

  const changeBoard = (name: string) => {
    setBoardName(name)
    // Projects and tasks belong to a board.
    setParentPath(NONE)
    setProject(NONE)
  }

  const create = async (event: FormEvent) => {
    event.preventDefault()
    if (!canCreate) return
    const hours = Number(estimate.trim().replace(',', '.') || '0')
    if (!Number.isFinite(hours) || hours < 0) {
      setError('La estimación tiene que ser un número de horas.')
      return
    }
    setSaving(true)
    setError(null)
    try {
      await onSubmit({
        kind: 'create-task',
        board: boardName,
        title: title.trim(),
        detail,
        priority,
        state,
        parentPath,
        endDate: '',
        dynamicEndDate: true,
        estimatedHours: hours,
        project,
        assignees: [],
        workflowId,
      })
      onClose()
    } catch (failure) {
      setError(dialogErrorMessage(failure, 'No se pudo crear la tarea.'))
      setSaving(false)
    }
  }

  return (
    <TaskManagerModal open onClose={onClose} size="md">
      <form className="tmd" onSubmit={(event) => void create(event)}>
        <DialogHeader title={parentPath ? 'Nueva subtarea' : 'Nueva tarea'} onClose={onClose} />
        <div className="tmd-body tmd-grid">
          <DialogField label="Tarea" wide>
            <input className="tmd-input" data-autofocus required maxLength={180} value={title} placeholder="Qué hay que hacer" onChange={(event) => setTitle(event.target.value)} />
          </DialogField>
          <DialogField label="Tablero">
            <DialogSelect value={boardName} options={boards.map((candidate) => ({ value: candidate.name, label: candidate.name }))} onChange={changeBoard} />
          </DialogField>
          <DialogField label="Estado">
            <DialogSelect
              value={state}
              options={columns.filter((column) => !column.archived).map((column) => ({ value: column.state, label: column.label }))}
              onChange={(value) => setState(value as TaskState)}
            />
          </DialogField>
          <DialogField label="Prioridad">
            <DialogSelect
              value={priority}
              options={PRIORITY_OPTIONS.map((option) => ({ value: option.name, label: option.name }))}
              onChange={(value) => setPriority(value as TaskPriority)}
            />
          </DialogField>
          <DialogField label="Estimación (h)">
            <input className="tmd-input" inputMode="decimal" value={estimate} placeholder="0" onChange={(event) => setEstimate(event.target.value)} />
          </DialogField>
          <DialogField label="Subtarea de">
            <DialogSelect
              value={parentPath}
              options={[{ value: NONE, label: 'Ninguna' }, ...parents.map((task) => ({ value: task.filePath, label: task.title }))]}
              onChange={setParentPath}
            />
          </DialogField>
          <DialogField label="Proyecto">
            <DialogSelect
              value={project}
              options={[{ value: NONE, label: 'Sin proyecto' }, ...(board?.projects ?? []).map((candidate) => ({ value: candidate.name, label: candidate.name }))]}
              onChange={setProject}
            />
          </DialogField>
          <DialogField label="Workflow" wide>
            <DialogSelect
              value={workflowId}
              options={[{ value: NONE, label: 'Sin workflow' }, ...workflows.map((workflow) => ({ value: workflow.id, label: workflow.name }))]}
              onChange={setWorkflowId}
            />
          </DialogField>
          <DialogField label="Detalle" wide>
            <textarea className="tmd-input tmd-textarea" rows={4} value={detail} placeholder="Opcional. Es el texto de la nota." onChange={(event) => setDetail(event.target.value)} />
          </DialogField>
          {error ? <p className="tmd-error is-wide" role="alert">{error}</p> : null}
        </div>
        <footer className="tmd-footer">
          <NotiaButton type="button" onClick={onClose} disabled={saving}>Cancelar</NotiaButton>
          <NotiaButton type="submit" variant="primary" disabled={!canCreate}>{saving ? 'Creando…' : 'Crear tarea'}</NotiaButton>
        </footer>
      </form>
    </TaskManagerModal>
  )
}
