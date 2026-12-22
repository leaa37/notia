import { useCallback, useEffect, useState } from 'react'
import { NotiaButton } from '../../common/NotiaButton'
import { subscribeBackend } from '../../../services/transport'
import {
  COPY_SYNC_EVENT,
  dismissSyncConflict,
  fetchSyncConflicts,
  type SyncConflictItem,
} from '../../../services/connection/connectionRuntime'
import { SettingsCard, SettingsRow } from './SettingsControls'

type LoadState = { kind: 'loading' } | { kind: 'ready'; items: SyncConflictItem[] } | { kind: 'error'; message: string }

function errorMessage(error: unknown): string {
  if (typeof error === 'object' && error !== null && 'message' in error && typeof error.message === 'string') return error.message
  return 'No se pudieron leer los conflictos.'
}

const dateFormat = new Intl.DateTimeFormat('es-AR', { dateStyle: 'short', timeStyle: 'short' })

/**
 * «Conflictos de sincronización»: what a sync could not reconcile by itself
 * (a note edited on both sides at the same lines, a file kept with a
 * conflict copy, a row that did not fit). Rust decides and keeps them; this
 * only lists them and lets the person dismiss what they already checked.
 */
export function SyncConflictsSection({ libraryId }: { libraryId: string | null }) {
  const [state, setState] = useState<LoadState>({ kind: 'loading' })
  const [busy, setBusy] = useState<string | null>(null)

  const load = useCallback(async () => {
    if (!libraryId) return
    try {
      const view = await fetchSyncConflicts(libraryId)
      setState({ kind: 'ready', items: view.items })
    } catch (error) {
      setState({ kind: 'error', message: errorMessage(error) })
    }
  }, [libraryId])

  useEffect(() => {
    void load()
    let active = true
    let stop: (() => void) | undefined
    void subscribeBackend(COPY_SYNC_EVENT, () => void load()).then((unsubscribe) => {
      if (active) stop = unsubscribe
      else unsubscribe()
    })
    return () => {
      active = false
      stop?.()
    }
  }, [load])

  if (!libraryId) return null
  if (state.kind === 'ready' && state.items.length === 0) return null

  const dismiss = async (item: SyncConflictItem) => {
    setBusy(item.id)
    try {
      const view = await dismissSyncConflict(libraryId, item)
      setState({ kind: 'ready', items: view.items })
    } catch (error) {
      setState({ kind: 'error', message: errorMessage(error) })
    } finally {
      setBusy(null)
    }
  }

  return (
    <SettingsCard title="Conflictos de sincronización">
      {state.kind === 'loading' ? <p className="notia-settings-note">Leyendo conflictos…</p> : null}
      {state.kind === 'error' ? (
        <p className="notia-settings-note" role="alert">
          {state.message}{' '}
          <NotiaButton size="sm" variant="ghost" onClick={() => void load()}>Reintentar</NotiaButton>
        </p>
      ) : null}
      {state.kind === 'ready'
        ? state.items.map((item) => (
            <SettingsRow key={`${item.kind}-${item.id}`} label={item.title} description={`${dateFormat.format(new Date(item.atMs))} · ${item.detail}`}>
              <NotiaButton size="sm" variant="ghost" disabled={busy === item.id} onClick={() => void dismiss(item)}>
                Listo
              </NotiaButton>
            </SettingsRow>
          ))
        : null}
    </SettingsCard>
  )
}
