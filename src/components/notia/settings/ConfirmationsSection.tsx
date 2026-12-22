import { useEffect, useState } from 'react'
import { ChevronRight } from 'lucide-react'
import { listConfirmationOperations, type ConfirmationGroup } from '../../../services/ai/aiRuntime'
import { SettingsCard, SettingsNotice, SettingsRow, SettingsSwitch } from './SettingsControls'

interface ConfirmationsSectionProps {
  /** Operations that run without asking. */
  skipped: string[]
  onChange: (skipped: string[]) => void
}

/**
 * Which operations of the agent ask for confirmation. Rust lists them and
 * decides at run time; this card only shows the list and sends the choice.
 */
export function ConfirmationsSection({ skipped, onChange }: ConfirmationsSectionProps) {
  const [groups, setGroups] = useState<ConfirmationGroup[] | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    let active = true
    listConfirmationOperations()
      .then((value) => { if (active) setGroups(value) })
      .catch((reason) => {
        if (active) setError(reason instanceof Error && reason.message ? reason.message : 'No se pudo leer la lista de operaciones.')
      })
    return () => { active = false }
  }, [])

  const skippedSet = new Set(skipped)
  const setAsks = (names: string[], asks: boolean) => {
    const next = new Set(skippedSet)
    names.forEach((name) => { if (asks) next.delete(name); else next.add(name) })
    onChange([...next].sort())
  }

  return (
    <SettingsCard title="Confirmaciones">
      <SettingsRow
        label="Operaciones que piden confirmación"
        description="Con el interruptor encendido, el asistente te muestra el cambio y espera tu respuesta antes de hacerlo. Apagado, lo hace sin preguntar. Leer y buscar nunca piden confirmación."
      />
      {error ? <SettingsNotice tone="error">{error}</SettingsNotice> : null}
      {!groups && !error ? <SettingsNotice tone="loading">Cargando operaciones…</SettingsNotice> : null}
      {groups?.length === 0 ? <SettingsNotice tone="idle">No hay operaciones que pidan confirmación.</SettingsNotice> : null}
      {groups?.map((group) => {
        const names = group.tools.map((tool) => tool.name)
        const asking = names.filter((name) => !skippedSet.has(name)).length
        return (
          <details key={group.id} className="notia-settings-confirmations-group">
            <summary>
              <ChevronRight size={16} aria-hidden="true" className="notia-settings-confirmations-chevron" />
              <span className="notia-settings-confirmations-title">{group.label}</span>
              <span className="notia-settings-confirmations-count">{asking} de {names.length} piden confirmación</span>
            </summary>
            <SettingsRow label="Todas" htmlFor={`notia-confirm-${group.id}`} inline>
              <SettingsSwitch
                id={`notia-confirm-${group.id}`}
                label={`Todas las operaciones de ${group.label} piden confirmación`}
                checked={asking === names.length}
                onChange={(asks) => setAsks(names, asks)}
              />
            </SettingsRow>
            {group.tools.map((tool) => (
              <SettingsRow key={tool.name} label={tool.label} htmlFor={`notia-confirm-${tool.name}`} inline>
                <SettingsSwitch
                  id={`notia-confirm-${tool.name}`}
                  label={`${tool.label}: pide confirmación`}
                  checked={!skippedSet.has(tool.name)}
                  onChange={(asks) => setAsks([tool.name], asks)}
                />
              </SettingsRow>
            ))}
          </details>
        )
      })}
    </SettingsCard>
  )
}
