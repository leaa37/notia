import { useEffect, useState } from 'react'
import { NotiaButton } from '../../../../components/common/NotiaButton'
import { canPickTaskImportFolder, importTasks, pickTaskImportFolder, readTaskImportPreview, type TaskManagerBackendContext } from '../../services/taskManagerService'
import type { TaskImportFolder, TaskImportPreview } from '../../types/taskImportTypes'
import { Icon } from '../card/icons'
import { dialogErrorMessage } from '../common/dialogError'
import { DialogHeader } from '../common/DialogFields'
import { TaskManagerModal } from '../common/TaskManagerModal'
import '../../styles/taskDialogs.css'

interface TaskImportDialogProps {
  context: TaskManagerBackendContext
  onClose: () => void
  /** The import finished; the summary is for the person. */
  onImported: (summary: string) => void
}

/** Brings the tasks, teams and workflows of the Obsidian plugin. Mounted while open. */
export function TaskImportDialog({ context, onClose, onImported }: TaskImportDialogProps) {
  /** Null: this same library. */
  const [folder, setFolder] = useState<TaskImportFolder | null>(null)
  const [preview, setPreview] = useState<TaskImportPreview | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState<'reading' | 'picking' | 'importing' | null>('reading')

  useEffect(() => {
    let current = true
    setBusy('reading')
    setPreview(null)
    setError(null)
    readTaskImportPreview(context, folder?.token ?? null)
      .then((next) => { if (current) setPreview(next) })
      .catch((failure: unknown) => { if (current) setError(dialogErrorMessage(failure, 'No se pudo leer la carpeta.')) })
      .finally(() => { if (current) setBusy(null) })
    return () => { current = false }
  }, [context, folder])

  const pick = async () => {
    setBusy('picking')
    setError(null)
    try {
      const picked = await pickTaskImportFolder()
      if (picked) setFolder(picked)
      else setBusy(null)
    } catch (failure) {
      setError(dialogErrorMessage(failure, 'No se pudo elegir la carpeta.'))
      setBusy(null)
    }
  }

  const run = async () => {
    setBusy('importing')
    setError(null)
    try {
      const result = await importTasks(context, folder?.token ?? null)
      onImported(result.changed ? `Importado: ${result.summary}` : result.summary)
      onClose()
    } catch (failure) {
      setError(dialogErrorMessage(failure, 'No se pudo importar.'))
      setBusy(null)
    }
  }

  return (
    <TaskManagerModal open onClose={busy === 'importing' ? () => undefined : onClose} size="md">
      <div className="tmd">
        <DialogHeader
          title="Importar desde Obsidian"
          subtitle="Trae las tareas de «Tareas» y los equipos y workflows del plugin. Las notas originales no se tocan."
          onClose={onClose}
        />
        <div className="tmd-body">
          <div className="tmd-source">
            <Icon name="folder" size={16} />
            <span className="tmd-grow">
              <span className="tmd-label">Desde</span>
              <strong>{folder ? folder.name : 'Esta biblioteca'}</strong>
            </span>
            {canPickTaskImportFolder() ? <NotiaButton onClick={() => void pick()} disabled={busy !== null}>Elegir carpeta…</NotiaButton> : null}
          </div>
          {busy === 'reading' ? <p className="tmd-muted" role="status">Leyendo las notas…</p> : null}
          {error ? <p className="tmd-error" role="alert">{error}</p> : null}
          {preview ? (
            <>
              <p className="tmd-summary" role="status">{preview.summary}</p>
              {preview.boards.length ? (
                <ul className="tmd-list" aria-label="Tableros">
                  {preview.boards.map((board) => (
                    <li key={board.name}>
                      <span className="tm-dot" style={{ ['--tm-dot' as string]: board.color }} />
                      <span className="tmd-grow tm-ellipsis">{board.name}</span>
                      {board.isNew ? <span className="tmd-tag">nuevo</span> : null}
                      <span className="tmd-muted">{board.tasks === 1 ? '1 tarea' : `${board.tasks} tareas`}</span>
                    </li>
                  ))}
                </ul>
              ) : null}
              {preview.workflows.length ? (
                <ul className="tmd-list" aria-label="Workflows">
                  {preview.workflows.map((workflow) => (
                    <li key={workflow.name}>
                      <Icon name="workflow" size={14} />
                      <span className="tmd-grow tm-ellipsis">{workflow.name}</span>
                      <span className={workflow.isNew ? 'tmd-tag' : 'tmd-muted'}>{workflow.isNew ? 'nuevo' : 'ya está'}</span>
                    </li>
                  ))}
                </ul>
              ) : null}
              {preview.warnings.map((warning) => <p key={warning} className="tmd-notice">{warning}</p>)}
              {preview.skippedTotal > 0 ? (
                <details className="tmd-details">
                  <summary>{preview.skippedTotal === 1 ? '1 nota queda afuera' : `${preview.skippedTotal} notas quedan afuera`}</summary>
                  <ul className="tmd-plain">
                    {preview.skipped.map((note, index) => <li key={`${note.name}-${index}`}><strong>{note.name}</strong>: {note.reason}</li>)}
                    {preview.skippedTotal > preview.skipped.length ? <li>…y {preview.skippedTotal - preview.skipped.length} más.</li> : null}
                  </ul>
                </details>
              ) : null}
            </>
          ) : null}
        </div>
        <footer className="tmd-footer">
          <NotiaButton onClick={onClose} disabled={busy === 'importing'}>Cancelar</NotiaButton>
          <NotiaButton variant="primary" onClick={() => void run()} disabled={busy !== null || !preview?.canImport}>
            {busy === 'importing' ? 'Importando…' : 'Importar'}
          </NotiaButton>
        </footer>
      </div>
    </TaskManagerModal>
  )
}
