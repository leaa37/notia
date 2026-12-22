import { useState } from 'react'
import { NotiaButton } from '../../common/NotiaButton'
import { readDiagnostics, saveDiagnostics } from '../../../services/diagnostics/diagnosticsService'
import { SettingsCard, SettingsRow } from './SettingsControls'

type DiagnosticsState =
  | { kind: 'idle' }
  | { kind: 'working' }
  | { kind: 'saved'; path: string }
  | { kind: 'copied' }
  | { kind: 'error'; message: string }

function errorMessage(error: unknown): string {
  if (typeof error === 'object' && error !== null && 'message' in error && typeof error.message === 'string') return error.message
  return 'No se pudo preparar el diagnóstico.'
}

/**
 * «Diagnóstico»: the recent log of this device (operations and errors, never
 * content) saved as a file of the library, which syncs to the host, or
 * copied. It is what lets a phone without a cable report why it froze.
 */
export function DiagnosticsSection({ libraryId }: { libraryId: string | null }) {
  const [state, setState] = useState<DiagnosticsState>({ kind: 'idle' })
  const working = state.kind === 'working'

  const save = async () => {
    if (!libraryId) return
    setState({ kind: 'working' })
    try {
      const saved = await saveDiagnostics(libraryId)
      setState({ kind: 'saved', path: saved.path })
    } catch (error) {
      setState({ kind: 'error', message: errorMessage(error) })
    }
  }

  const copy = async () => {
    setState({ kind: 'working' })
    try {
      const report = await readDiagnostics()
      await navigator.clipboard.writeText(report.text)
      setState({ kind: 'copied' })
    } catch (error) {
      setState({ kind: 'error', message: errorMessage(error) })
    }
  }

  return (
    <SettingsCard title="Diagnóstico">
      <SettingsRow
        label="Registro de este dispositivo"
        description="Guarda las operaciones y errores recientes, sin el contenido de tus notas, para averiguar por qué Notia se trabó o se cerró."
      >
        <div className="notia-settings-toolbar">
          <NotiaButton size="sm" variant="secondary" disabled={working || !libraryId} onClick={() => void save()}>
            Guardar en la biblioteca
          </NotiaButton>
          <NotiaButton size="sm" variant="ghost" disabled={working} onClick={() => void copy()}>
            Copiar
          </NotiaButton>
        </div>
      </SettingsRow>
      <p className="notia-settings-note" role="status" aria-live="polite">
        {state.kind === 'working' ? 'Preparando el diagnóstico…' : null}
        {state.kind === 'saved' ? `Guardado en ${state.path}.` : null}
        {state.kind === 'copied' ? 'Diagnóstico copiado.' : null}
        {state.kind === 'error' ? state.message : null}
      </p>
    </SettingsCard>
  )
}
