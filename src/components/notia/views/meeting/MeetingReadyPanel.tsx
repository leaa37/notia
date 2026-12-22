import { Mic, MonitorSpeaker, Activity } from 'lucide-react'
import { MeetingAiContextSection } from './MeetingAiContextPicker'
import { MeetingLevelBars } from './MeetingLevelBars'
import { MeetingOptions, type MeetingOptionsProps } from './MeetingOptions'
import { MEETING_SOURCE_PANEL_ID } from './MeetingSourceTabs'
import { sourceStatus } from './meetingDisplay'
import type { MeetingAiContextState } from './useMeetingAiContext'
import type { AudioDevicesState } from './useAudioDevices'
import type { AudioDevice } from '../../../../services/speech/speechService'
import type { SpeechLevelHistory } from './useSpeechLevels'

export type MeetingSource = 'microphone' | 'system'

const METER_BARS = 28

/** The live recording's setup: what it records and how to start. */
export interface MeetingLiveSetupProps {
  canStart: boolean
  isStarting: boolean
  onStart: () => void
  systemAudioSupported: boolean
  sources: Record<MeetingSource, boolean>
  onToggleSource: (source: MeetingSource) => void
  isChecking: boolean
  onToggleCheck: () => void
  levels: SpeechLevelHistory
}

interface MeetingReadyPanelProps extends MeetingOptionsProps, MeetingLiveSetupProps {
  microphoneLabel: string
  aiContext: MeetingAiContextState
  /** The devices to choose from, where the platform lets the person choose. */
  audioDevices?: AudioDevicesState
}

/** What a source records: a chosen device, or the system default. */
function DevicePicker({
  source,
  label,
  devices,
  chosen,
  onChoose,
}: {
  source: MeetingSource
  label: string
  devices: AudioDevice[]
  chosen: string | null
  onChoose: (source: MeetingSource, name: string | null) => void
}) {
  const fallback = devices.find((device) => device.isDefault)
  const effective = devices.find((device) => device.name === chosen) ?? fallback
  return (
    <>
      <select
        className="notia-meeting-device-select"
        aria-label={`Dispositivo de ${label.toLowerCase()}`}
        value={chosen ?? ''}
        onChange={(event) => onChoose(source, event.target.value || null)}
      >
        <option value="">Predeterminado de Windows{fallback ? ` · ${fallback.name}` : ''}</option>
        {devices.map((device) => (
          <option key={device.name} value={device.name}>
            {device.name}{device.isVirtual ? ' (virtual)' : ''}
          </option>
        ))}
      </select>
      {effective?.isVirtual ? (
        <small className="notia-meeting-device-warning">
          Es un dispositivo virtual: procesa el audio antes de Notia y puede bajar la precisión de la transcripción.
        </small>
      ) : null}
    </>
  )
}

export function MeetingReadyPanel({
  canStart,
  isStarting,
  onStart,
  microphoneLabel,
  aiContext,
  audioDevices,
  systemAudioSupported,
  sources,
  onToggleSource,
  isChecking,
  onToggleCheck,
  levels,
  ...options
}: MeetingReadyPanelProps) {
  const sourceCards = [
    {
      id: 'microphone' as const,
      name: 'Micrófono',
      device: microphoneLabel,
      icon: Mic,
      available: true,
      levels: levels.microphone,
    },
    {
      id: 'system' as const,
      name: 'Audio de la computadora',
      device: systemAudioSupported ? 'Salida predeterminada · captura nativa' : 'Disponible solo en Windows y Linux',
      icon: MonitorSpeaker,
      available: systemAudioSupported,
      levels: levels.system,
    },
  ]

  const choices = audioDevices?.devices?.supported ? { ...audioDevices.devices, choose: audioDevices.choose } : null

  return (
    <div className="notia-meeting-ready" id={MEETING_SOURCE_PANEL_ID} role="tabpanel">
      <section className="notia-meeting-card notia-meeting-setup" aria-label="Preparar la grabación">
        <div className="notia-meeting-hero">
          <button
            type="button"
            className="notia-meeting-record-button"
            onClick={onStart}
            disabled={!canStart || isStarting}
            aria-label="Iniciar grabación"
            aria-describedby="meeting-record-shortcut"
          >
            <Mic size={36} aria-hidden="true" />
          </button>
          <strong aria-hidden="true">{isStarting ? 'Iniciando captura de audio…' : 'Iniciar grabación'}</strong>
          <span id="meeting-record-shortcut" className="notia-meeting-shortcut">
            <kbd>Ctrl</kbd><kbd>Shift</kbd><kbd>R</kbd>
          </span>
        </div>

        <div className="notia-meeting-sources">
          {sourceCards.map((source) => {
            const enabled = source.available && sources[source.id]
            const status = sourceStatus(source.available, enabled, isChecking, source.levels)
            const Icon = source.icon
            return (
              <div key={source.id} className="notia-meeting-source-card" data-enabled={enabled ? 'true' : 'false'}>
                <div className="notia-meeting-source-head">
                  <span className="notia-meeting-source-icon" aria-hidden="true"><Icon size={17} /></span>
                  <span className="notia-meeting-source-text">
                    <strong>{source.name}</strong>
                    {choices && source.available ? (
                      <DevicePicker
                        source={source.id}
                        label={source.name}
                        devices={source.id === 'microphone' ? choices.microphones : choices.outputs}
                        chosen={source.id === 'microphone' ? choices.microphone : choices.output}
                        onChoose={choices.choose}
                      />
                    ) : (
                      <small>{source.device}</small>
                    )}
                  </span>
                  <button
                    type="button"
                    role="switch"
                    className="notia-meeting-switch"
                    aria-checked={enabled}
                    aria-label={`${enabled ? 'Desactivar' : 'Activar'} ${source.name.toLowerCase()}`}
                    disabled={!source.available}
                    onClick={() => onToggleSource(source.id)}
                  >
                    <span aria-hidden="true" />
                  </button>
                </div>
                <div className="notia-meeting-source-meter">
                  <MeetingLevelBars levels={enabled && isChecking ? source.levels : []} count={METER_BARS} highlight={METER_BARS} maxHeight={16} />
                  <span role="status">{status}</span>
                </div>
              </div>
            )
          })}
        </div>

        <MeetingOptions {...options} />
        <MeetingAiContextSection state={aiContext} />

        <div className="notia-meeting-setup-footer">
          <p>{systemAudioSupported
            ? 'Notia mezcla ambas fuentes internamente. No requiere dispositivos virtuales ni cambiar la entrada del sistema; los dispositivos elegidos también se usan para el dictado.'
            : 'En este dispositivo Notia graba el micrófono; el audio interno de otras aplicaciones solo se captura en Windows y Linux.'}</p>
          <button type="button" className="notia-meeting-chip-button" aria-pressed={isChecking} onClick={onToggleCheck}>
            <Activity size={14} aria-hidden="true" />
            {isChecking ? 'Detener prueba' : 'Probar audio'}
          </button>
        </div>
      </section>

      <ol className="notia-meeting-steps">
        <li><span>1</span><div><strong>Grabá</strong><small>La transcripción aparece en vivo.</small></div></li>
        <li><span>2</span><div><strong>Finalizá</strong><small>Notia separa a cada hablante.</small></div></li>
        <li><span>3</span><div><strong>Pasá por IA</strong><small>Resumen, puntos clave y tareas.</small></div></li>
      </ol>
    </div>
  )
}
