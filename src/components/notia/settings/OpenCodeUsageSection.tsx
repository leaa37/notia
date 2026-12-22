import { useCallback, useEffect, useState } from 'react'
import { NotiaButton } from '../../common/NotiaButton'
import { SettingsBadge, SettingsCard, SettingsFooter, SettingsRow } from './SettingsControls'
import { getOpenCodeUsage, type OpenCodeUsageMeter } from '../../../services/ai/aiRuntime'
import type { AiPreferences } from '../../../services/preferences/aiSettingsStorage'

function messageOf(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message
  return fallback
}

function resetLabel(resetsAt: string | undefined): string {
  const date = resetsAt ? new Date(resetsAt) : null
  if (!date || Number.isNaN(date.getTime())) return ''
  return `Se renueva el ${date.toLocaleString('es-AR', { weekday: 'short', day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' })}.`
}

/**
 * «Uso de OpenCode Go»: cuánto se usó de cada límite del plan (5 horas,
 * semana y mes) y cuánto queda. Rust lo lee de Go y calcula el margen; acá
 * solo se muestra y se pide de nuevo.
 */
export function OpenCodeUsageSection({ preferences }: { preferences: AiPreferences }) {
  const [meters, setMeters] = useState<OpenCodeUsageMeter[] | null>(null)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState('')

  const refresh = useCallback(async () => {
    setLoading(true)
    setError('')
    try {
      setMeters(await getOpenCodeUsage(preferences))
    } catch (reason) {
      setMeters(null)
      setError(messageOf(reason, 'No se pudo leer el uso de OpenCode Go.'))
    } finally {
      setLoading(false)
    }
  }, [preferences])

  // Read when the card appears and when the preferences change; «Actualizar» reads it again.
  useEffect(() => { void refresh() }, [refresh])

  const footer = loading ? 'Consultando el uso…' : error || (meters?.length === 0 ? 'OpenCode Go no informó límites.' : 'Los límites cuentan el costo de cada pedido, no la cantidad de mensajes.')
  return (
    <SettingsCard title="Uso de OpenCode Go">
      {(meters ?? []).map((meter) => (
        <SettingsRow
          key={meter.id}
          label={meter.label}
          badge={<SettingsBadge tone={meter.exhausted ? undefined : 'accent'}>{meter.exhausted ? 'Agotado' : `Queda ${meter.remainingPercent}%`}</SettingsBadge>}
          description={`Usado ${meter.usedPercent}%. ${resetLabel(meter.resetsAt)}`.trim()}
        >
          <div
            className="notia-settings-image-progress"
            data-exhausted={meter.exhausted ? 'true' : undefined}
            role="progressbar"
            aria-label={`Uso de ${meter.label}`}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={meter.usedPercent}
          >
            <span style={{ width: `${meter.usedPercent}%` }} />
          </div>
        </SettingsRow>
      ))}
      <SettingsFooter tone={loading ? 'loading' : error ? 'error' : 'idle'} message={footer}>
        <NotiaButton onClick={() => { void refresh() }} disabled={loading}>
          {loading ? 'Actualizando…' : 'Actualizar'}
        </NotiaButton>
      </SettingsFooter>
    </SettingsCard>
  )
}
