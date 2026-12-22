import { useEffect, useState } from 'react'
import { X } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import type { NotiaLibrary } from '../../../types/notia'
import { listWorkflowRuns, workflowsErrorMessage } from '../services/workflowsService'
import type { RunView } from '../types/workflowsTypes'

const STATUS_LABELS: Record<RunView['status'], string> = {
  running: 'Corriendo',
  completed: 'Terminado',
  failed: 'Falló',
  stopped: 'Detenido',
  cancelled: 'Cancelado',
}

const TRIGGER_LABELS: Record<RunView['trigger'], string> = {
  chat: 'Chat',
  action: 'Acción IA',
  task: 'Tarea IA',
  manual: 'Panel',
}

interface WorkflowRunsPanelProps {
  library: NotiaLibrary
  name: string
  /** Sube cuando termina una corrida, para recargar la lista. */
  refresh: number
  selectedId: string | null
  onSelect: (run: RunView) => void
  onClose: () => void
}

/** Las corridas de la última semana de un workflow; tocar una la muestra en el lienzo. */
export function WorkflowRunsPanel({ library, name, refresh, selectedId, onSelect, onClose }: WorkflowRunsPanelProps) {
  const [runs, setRuns] = useState<RunView[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    let alive = true
    listWorkflowRuns(library, name)
      .then((list) => { if (alive) { setRuns(list); setError(null) } })
      .catch((reason) => { if (alive) setError(workflowsErrorMessage(reason)) })
    return () => { alive = false }
  }, [library, name, refresh])

  return (
    <aside className="wf-detail" aria-label="Historial de corridas">
      <header className="wf-detail__header">
        <h2>Historial</h2>
        <NotiaButton type="button" variant="ghost" size="icon" aria-label="Cerrar el historial" onClick={onClose}><X size={16} /></NotiaButton>
      </header>
      <div className="wf-detail__body">
        {error ? <p className="wf-error" role="alert">{error}</p> : null}
        {runs === null && !error ? <p className="wf-muted" role="status">Cargando…</p> : null}
        {runs?.length === 0 ? <p className="wf-muted">Todavía no corrió. Las corridas se guardan una semana.</p> : null}
        <ul className="wf-runs">
          {(runs ?? []).map((run) => (
            <li key={run.id}>
              <button type="button" className="wf-runs__item" data-status={run.status} aria-current={run.id === selectedId ? 'true' : undefined} onClick={() => onSelect(run)}>
                <span className="wf-status" data-status={run.status}>{STATUS_LABELS[run.status]}</span>
                <span>{new Date(run.startedMs).toLocaleString()}</span>
                <span className="wf-muted">{TRIGGER_LABELS[run.trigger]}</span>
                {run.error ? <span className="wf-error">{run.error}</span> : null}
                {run.stopReason ? <span>{run.stopReason}</span> : null}
              </button>
            </li>
          ))}
        </ul>
      </div>
    </aside>
  )
}
