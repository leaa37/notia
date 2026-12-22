import { useCallback, useEffect, useState } from 'react'
import { NotiaButton } from '../../common/NotiaButton'
import { backendPlatform } from '../../../services/transport'
import {
  allowLocationAlways,
  fetchDeviceLocations,
  fetchLocationSharing,
  forgetDeviceLocation,
  requestDeviceLocations,
  sendLocationNow,
  setLocationSharing,
  type DeviceFix,
  type DeviceLocation,
  type LocationSharingView,
} from '../../../services/connection/deviceLocationRuntime'
import { SettingsCard, SettingsFooter, SettingsRow, SettingsSwitch } from './SettingsControls'

const timeFormat = new Intl.DateTimeFormat('es-AR', { day: '2-digit', month: '2-digit', hour: '2-digit', minute: '2-digit', hour12: false })

function messageOf(error: unknown, fallback: string): string {
  if (error instanceof Error && error.message) return error.message
  if (error && typeof error === 'object' && 'message' in error && typeof error.message === 'string') return error.message
  return fallback
}

function fixText(fix: DeviceFix): string {
  const accuracy = fix.accuracy === undefined ? '' : ` · ±${Math.round(fix.accuracy)} m`
  return `${timeFormat.format(new Date(fix.at))}${accuracy}`
}

/**
 * «Ubicación del dispositivo» in Settings → General. On Android: the switch
 * that shares this device's location with its host. On a computer: where
 * each device that shares it was. Rust decides everything; this only shows
 * it and sends the person's choice.
 */
export function DeviceLocationSection() {
  const platform = backendPlatform()
  if (platform === 'android') return <PhoneLocationSharing />
  if (platform === 'windows' || platform === 'linux') return <ComputerDeviceLocations />
  return null
}

function PhoneLocationSharing() {
  const [view, setView] = useState<LocationSharingView | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const load = useCallback(() => {
    fetchLocationSharing()
      .then(setView)
      .catch((reason: unknown) => setError(messageOf(reason, 'No se pudo leer si se comparte la ubicación.')))
  }, [])

  useEffect(() => {
    load()
    // The person comes back from Android's permission page.
    const onVisible = () => {
      if (document.visibilityState === 'visible') load()
    }
    document.addEventListener('visibilitychange', onVisible)
    return () => document.removeEventListener('visibilitychange', onVisible)
  }, [load])

  const run = async (action: () => Promise<LocationSharingView>, fallback: string) => {
    setBusy(true)
    setError(null)
    try {
      setView(await action())
    } catch (reason) {
      setError(messageOf(reason, fallback))
      load()
    } finally {
      setBusy(false)
    }
  }

  const unavailable = view?.state === 'unavailable'
  const footer = error
    ? { tone: 'error' as const, message: error }
    : view?.lastError
      ? { tone: 'error' as const, message: `No se envió la última: ${view.lastError}` }
      : view?.lastSent
        ? { tone: 'success' as const, message: `Última enviada: ${timeFormat.format(new Date(view.lastSent))}.` }
        : null

  return (
    <SettingsCard title="Ubicación de este dispositivo">
      <SettingsRow
        label="Compartir la ubicación con tu computadora"
        description={view?.message ?? 'Leyendo…'}
        htmlFor="notia-location-sharing"
        inline
      >
        <SettingsSwitch
          id="notia-location-sharing"
          label="Compartir la ubicación con tu computadora"
          checked={view?.enabled ?? false}
          disabled={view === null || busy || (unavailable && !view.enabled)}
          onChange={(next) => void run(() => setLocationSharing(next), 'No se pudo cambiar la ubicación compartida.')}
        />
      </SettingsRow>
      {view?.enabled && !unavailable ? (
        <SettingsFooter tone={footer?.tone ?? 'idle'} message={footer?.message ?? 'Todavía no se envió ninguna.'}>
          {view.canAllowAlways ? (
            <NotiaButton size="sm" variant="ghost" disabled={busy} onClick={() => void run(allowLocationAlways, 'No se pudo abrir el permiso de Android.')}>
              Permitir todo el tiempo
            </NotiaButton>
          ) : null}
          <NotiaButton size="sm" variant="ghost" disabled={busy} onClick={() => void run(sendLocationNow, 'No se pudo enviar la ubicación.')}>
            Enviar ahora
          </NotiaButton>
        </SettingsFooter>
      ) : error ? (
        <p className="notia-settings-note" role="alert">{error}</p>
      ) : null}
    </SettingsCard>
  )
}

/** `busy` while the computer waits for its phones. */
const ASKING = 'asking'

function ComputerDeviceLocations() {
  const [devices, setDevices] = useState<DeviceLocation[] | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [requestMessage, setRequestMessage] = useState<string | null>(null)

  const load = useCallback(() => {
    setError(null)
    fetchDeviceLocations()
      .then(setDevices)
      .catch((reason: unknown) => setError(messageOf(reason, 'No se pudieron leer las ubicaciones.')))
  }, [])

  useEffect(load, [load])

  const askNow = async () => {
    setBusy(ASKING)
    setError(null)
    setRequestMessage(null)
    try {
      const answer = await requestDeviceLocations()
      setDevices(answer.devices)
      setRequestMessage(answer.message)
    } catch (reason) {
      setError(messageOf(reason, 'No se pudo pedir la ubicación.'))
    } finally {
      setBusy(null)
    }
  }

  const forget = async (device: DeviceLocation) => {
    setBusy(device.deviceId)
    setError(null)
    try {
      setDevices(await forgetDeviceLocation(device.deviceId))
    } catch (reason) {
      setError(messageOf(reason, 'No se pudo olvidar el dispositivo.'))
    } finally {
      setBusy(null)
    }
  }

  return (
    <SettingsCard title="Ubicación de tus dispositivos">
      {devices === null && !error ? <p className="notia-settings-note">Leyendo…</p> : null}
      {devices?.length === 0 ? (
        <p className="notia-settings-note">
          Ningún dispositivo compartió su ubicación. En la Notia de tu teléfono, encendé «Compartir la ubicación con tu computadora» en Configuración → General.
        </p>
      ) : null}
      {devices?.map((device) => (
        <SettingsRow
          key={device.deviceId}
          label={device.name}
          description={
            <>
              {fixText(device.last)}{' · '}
              <a href={device.last.mapUrl} target="_blank" rel="noopener noreferrer">Ver en el mapa</a>
              {device.history.length > 0 ? (
                <details className="notia-location-history">
                  <summary>Ubicaciones anteriores ({device.history.length})</summary>
                  <ul>
                    {device.history.map((fix) => (
                      <li key={fix.at}>
                        {fixText(fix)}{' · '}
                        <a href={fix.mapUrl} target="_blank" rel="noopener noreferrer">mapa</a>
                      </li>
                    ))}
                  </ul>
                </details>
              ) : null}
            </>
          }
        >
          <NotiaButton size="sm" variant="ghost" disabled={busy !== null} onClick={() => void forget(device)}>
            Olvidar
          </NotiaButton>
        </SettingsRow>
      ))}
      {error ? (
        <SettingsFooter tone="error" message={error}>
          <NotiaButton size="sm" variant="ghost" onClick={load}>Reintentar</NotiaButton>
        </SettingsFooter>
      ) : devices && devices.length > 0 ? (
        <SettingsFooter
          tone={requestMessage ? 'success' : 'idle'}
          message={
            busy === ASKING
              ? 'Pidiendo la ubicación a tus dispositivos… puede tardar hasta 45 segundos.'
              : (requestMessage ?? 'Cada teléfono envía su ubicación cada minuto.')
          }
        >
          <NotiaButton size="sm" variant="ghost" disabled={busy !== null} onClick={() => void askNow()}>
            {busy === ASKING ? 'Pidiendo…' : 'Pedir ubicación ahora'}
          </NotiaButton>
          <NotiaButton size="sm" variant="ghost" disabled={busy !== null} onClick={load}>Actualizar</NotiaButton>
        </SettingsFooter>
      ) : null}
    </SettingsCard>
  )
}
