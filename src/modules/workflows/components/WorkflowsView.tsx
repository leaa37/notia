import { useCallback, useEffect, useState, type FormEvent } from 'react'
import { Bot, Copy, Plus, Trash2, Waypoints } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import { useAppDispatch } from '../../../store/hooks'
import { setRightChatPanelOpen } from '../../../features/ui/uiSlice'
import type { NotiaLibrary } from '../../../types/notia'
import {
  createWorkflow,
  deleteWorkflow,
  duplicateWorkflow,
  getWorkflowPalette,
  listWorkflows,
  subscribeToWorkflowRuns,
  subscribeToWorkflows,
  workflowsErrorMessage,
} from '../services/workflowsService'
import type { Palette, WorkflowCard, WorkflowList } from '../types/workflowsTypes'
import { subscribeOpenWorkflow, takeRequestedWorkflow } from '../services/workflowNavigation'
import { WorkflowEditor } from './WorkflowEditor'
import '../styles/workflows.css'

interface WorkflowsViewProps {
  library: NotiaLibrary
  onOpenFile: (path: string) => void
}

type NameDialog = { mode: 'create' } | { mode: 'duplicate'; from: string }

function WorkflowCardView({ card, onOpen, onDuplicate, onDelete }: { card: WorkflowCard; onOpen: () => void; onDuplicate: () => void; onDelete: () => void }) {
  return (
    <li className="wf-card" data-valid={card.valid}>
      <button type="button" className="wf-card__open" onClick={onOpen} aria-label={`Abrir ${card.name}`}>
        <span className="wf-card__top">
          <strong>{card.name}</strong>
          {card.valid ? null : <span className="wf-status" data-status="failed">Con errores</span>}
          {card.readOnly ? <span className="wf-status" data-status="pending">Solo lectura</span> : null}
          {card.usesImages ? <span className="wf-status" data-status="running">Imágenes</span> : null}
        </span>
        {card.description ? <span className="wf-card__description">{card.description}</span> : null}
        {card.error ? <span className="wf-error">{card.error}</span> : null}
        <span className="wf-muted">
          {card.nodeCount} nodo(s)
          {card.lastRun ? ` · Última corrida: ${card.lastRun.statusLabel.toLowerCase()} (${new Date(card.lastRun.startedMs).toLocaleString()})` : ' · Sin corridas'}
        </span>
      </button>
      <div className="wf-card__actions">
        <NotiaButton type="button" variant="ghost" size="sm" onClick={onDuplicate} aria-label={`Duplicar ${card.name}`}><Copy size={14} /> Duplicar</NotiaButton>
        <NotiaButton type="button" variant="ghost" size="sm" onClick={onDelete} aria-label={`Borrar ${card.name}`}><Trash2 size={14} /> Borrar</NotiaButton>
      </div>
    </li>
  )
}

/**
 * Workflows: cadenas de scripts de `.agent/scripts` con nodos IA e Imagen.
 * La lista, y el editor del que se abre.
 */
export function WorkflowsView({ library, onOpenFile }: WorkflowsViewProps) {
  const dispatch = useAppDispatch()
  const [list, setList] = useState<WorkflowList | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [open, setOpen] = useState<string | null>(null)
  const [palette, setPalette] = useState<Palette | null>(null)
  const [paletteLoading, setPaletteLoading] = useState(false)
  const [dialog, setDialog] = useState<NameDialog | null>(null)
  const [nameDraft, setNameDraft] = useState('')
  const [dialogError, setDialogError] = useState<string | null>(null)
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  const reload = useCallback(async () => {
    try {
      setList(await listWorkflows(library))
      setLoadError(null)
    } catch (reason) {
      setLoadError(workflowsErrorMessage(reason))
    }
  }, [library])

  const loadPalette = useCallback(async () => {
    setPaletteLoading(true)
    try {
      setPalette(await getWorkflowPalette(library))
    } catch (reason) {
      setLoadError(workflowsErrorMessage(reason))
    } finally {
      setPaletteLoading(false)
    }
  }, [library])

  useEffect(() => { void reload() }, [reload])
  useEffect(() => { if (open) void loadPalette() }, [open, loadPalette])
  // «Abrir workflow» from a chat reply.
  useEffect(() => {
    const requested = takeRequestedWorkflow()
    if (requested) setOpen(requested)
    return subscribeOpenWorkflow((name) => {
      takeRequestedWorkflow()
      setOpen(name)
    })
  }, [])

  useEffect(() => {
    let alive = true
    const stops: Array<() => void> = []
    const keep = (stop: () => void) => { if (alive) stops.push(stop); else stop() }
    void subscribeToWorkflows(library, () => { void reload() }).then(keep)
    void subscribeToWorkflowRuns(library, (progress) => { if (progress.run.status !== 'running') void reload() }).then(keep)
    return () => {
      alive = false
      stops.forEach((stop) => stop())
    }
  }, [library, reload])

  const submitName = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    if (!dialog) return
    setBusy(true)
    setDialogError(null)
    try {
      const created = dialog.mode === 'create' ? await createWorkflow(library, nameDraft) : await duplicateWorkflow(library, dialog.from, nameDraft)
      setDialog(null)
      setNameDraft('')
      await reload()
      setOpen(created.workflow.name)
    } catch (reason) {
      setDialogError(workflowsErrorMessage(reason))
    } finally {
      setBusy(false)
    }
  }

  const remove = async (name: string) => {
    setBusy(true)
    try {
      await deleteWorkflow(library, name)
      setConfirmDelete(null)
      await reload()
    } catch (reason) {
      setLoadError(workflowsErrorMessage(reason))
    } finally {
      setBusy(false)
    }
  }

  if (open) {
    return (
      <main className="notia-main wf-view">
        <WorkflowEditor
          library={library}
          name={open}
          palette={palette}
          paletteLoading={paletteLoading}
          onRefreshPalette={() => { void loadPalette() }}
          onBack={() => { setOpen(null); void reload() }}
          onOpenFile={onOpenFile}
          onOpenChat={() => dispatch(setRightChatPanelOpen(true))}
        />
      </main>
    )
  }

  const workflows = list?.workflows ?? []
  return (
    <main className="notia-main wf-view">
      <section className="wf-list" aria-labelledby="wf-list-title">
        <header className="wf-list__header">
          <Waypoints size={20} strokeWidth={1.9} aria-hidden="true" />
          <div>
            <h1 id="wf-list-title">Workflows</h1>
            <p>Cadenas de scripts de .agent/scripts conectados como nodos, con nodos IA e Imagen. Los corren las Acciones IA, las Tareas IA, el asistente y vos.</p>
          </div>
          <NotiaButton type="button" variant="primary" size="sm" onClick={() => { setDialog({ mode: 'create' }); setNameDraft(''); setDialogError(null) }}><Plus size={15} /> Nuevo</NotiaButton>
        </header>
        {list && !list.canRun ? <p className="wf-banner" data-tone="muted">{list.runUnavailable}</p> : null}
        {loadError ? <p className="wf-error" role="alert">{loadError}</p> : null}
        {!list && !loadError ? <p className="wf-muted" role="status">Cargando los workflows…</p> : null}
        {list && workflows.length === 0 ? (
          <div className="wf-empty">
            <p>Todavía no hay workflows.</p>
            <p>Creá uno vacío y armalo arrastrando scripts, o pedile al asistente «armá un workflow que…»: escribe los scripts que falten y lo deja listo para confirmar.</p>
            <div className="wf-card__actions">
              <NotiaButton type="button" variant="primary" size="sm" onClick={() => { setDialog({ mode: 'create' }); setNameDraft(''); setDialogError(null) }}><Plus size={15} /> Crear vacío</NotiaButton>
              <NotiaButton type="button" variant="secondary" size="sm" onClick={() => dispatch(setRightChatPanelOpen(true))}><Bot size={15} /> Crear con IA</NotiaButton>
            </div>
          </div>
        ) : null}
        <ul className="wf-cards">
          {workflows.map((card) => (
            <WorkflowCardView
              key={card.name}
              card={card}
              onOpen={() => setOpen(card.name)}
              onDuplicate={() => { setDialog({ mode: 'duplicate', from: card.name }); setNameDraft(`${card.name}_copia`); setDialogError(null) }}
              onDelete={() => setConfirmDelete(card.name)}
            />
          ))}
        </ul>
        {list && list.unreadable.length > 0 ? (
          <details className="wf-banner" data-tone="warning">
            <summary>{list.unreadable.length} archivo(s) que no se pudieron leer</summary>
            <ul>{list.unreadable.map((line) => <li key={line}>{line}</li>)}</ul>
          </details>
        ) : null}
      </section>
      {dialog ? (
        <div className="wf-dialog-backdrop" role="presentation" onClick={() => setDialog(null)}>
          <form className="wf-dialog" role="dialog" aria-modal="true" aria-labelledby="wf-name-title" onSubmit={(event) => { void submitName(event) }} onClick={(event) => event.stopPropagation()}>
            <h2 id="wf-name-title">{dialog.mode === 'create' ? 'Nuevo workflow' : `Duplicar ${dialog.from}`}</h2>
            <label className="wf-field">
              <span>Nombre (minúsculas, números y _)</span>
              <input autoFocus value={nameDraft} placeholder="gastos_del_mes" onChange={(event) => setNameDraft(event.target.value)} />
            </label>
            {dialogError ? <p className="wf-error" role="alert">{dialogError}</p> : null}
            <footer className="wf-dialog__footer">
              <NotiaButton type="button" variant="secondary" onClick={() => setDialog(null)}>Cancelar</NotiaButton>
              <NotiaButton type="submit" variant="primary" disabled={busy || !nameDraft.trim()}>{dialog.mode === 'create' ? 'Crear' : 'Duplicar'}</NotiaButton>
            </footer>
          </form>
        </div>
      ) : null}
      {confirmDelete ? (
        <div className="wf-dialog-backdrop" role="presentation" onClick={() => setConfirmDelete(null)}>
          <div className="wf-dialog" role="alertdialog" aria-modal="true" aria-labelledby="wf-delete-title" onClick={(event) => event.stopPropagation()}>
            <h2 id="wf-delete-title">¿Borrar {confirmDelete}?</h2>
            <p>Se borra el archivo .agent/workflows/{confirmDelete}.json. Las acciones que lo corren van a fallar hasta que elijas otro.</p>
            <footer className="wf-dialog__footer">
              <NotiaButton type="button" variant="secondary" onClick={() => setConfirmDelete(null)}>Cancelar</NotiaButton>
              <NotiaButton type="button" variant="danger" disabled={busy} onClick={() => { void remove(confirmDelete) }}><Trash2 size={14} /> Borrar</NotiaButton>
            </footer>
          </div>
        </div>
      ) : null}
    </main>
  )
}
