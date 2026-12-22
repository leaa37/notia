import { useEffect, useState } from 'react'
import { backendPlatform } from '../../../services/transport'
import { loadDevicePreferences, saveDevicePreferences } from '../../../services/preferences/devicePreferencesStorage'
import { SettingsCard, SettingsRow, SettingsSwitch } from './SettingsControls'

/**
 * «Mantener Notia activo en segundo plano» (Android): with it on, a
 * foreground service keeps the backend, its open databases and the sync
 * alive while the window is closed, so opening Notia only paints. The
 * backend starts and stops the service.
 */
export function KeepRunningSection() {
  const [keepRunning, setKeepRunning] = useState<boolean | null>(null)
  const [separateProcess, setSeparateProcess] = useState<boolean | null>(null)
  const [secondPass, setSecondPass] = useState<boolean | null>(null)
  const [error, setError] = useState<string | null>(null)
  const platform = backendPlatform()
  const android = platform === 'android'
  const computer = platform === 'windows' || platform === 'linux'

  useEffect(() => {
    if (!android && !computer) return
    let active = true
    loadDevicePreferences()
      .then((preferences) => {
        if (!active) return
        setKeepRunning(preferences.background?.keepRunning ?? false)
        setSeparateProcess(preferences.background?.separateProcess ?? false)
        setSecondPass(preferences.meetingSecondPass?.onComputer ?? true)
      })
      .catch(() => {
        if (!active) return
        setKeepRunning(false)
        setSeparateProcess(false)
        setSecondPass(true)
      })
    return () => {
      active = false
    }
  }, [android, computer])

  if (!android && !computer) return null

  // The section is saved whole: both switches travel together.
  const saveBackground = async (next: { keepRunning: boolean; separateProcess: boolean }, undo: () => void) => {
    setError(null)
    try {
      const saved = await saveDevicePreferences({ background: next })
      setKeepRunning(saved.background?.keepRunning ?? next.keepRunning)
      setSeparateProcess(saved.background?.separateProcess ?? next.separateProcess)
    } catch {
      undo()
      setError('No se pudo guardar la preferencia.')
    }
  }

  const change = (next: boolean) => {
    setKeepRunning(next)
    void saveBackground({ keepRunning: next, separateProcess: separateProcess ?? false }, () => setKeepRunning(!next))
  }

  const changeSeparateProcess = (next: boolean) => {
    setSeparateProcess(next)
    void saveBackground({ keepRunning: keepRunning ?? false, separateProcess: next }, () => setSeparateProcess(!next))
  }

  const changeSecondPass = async (next: boolean) => {
    setError(null)
    setSecondPass(next)
    try {
      const saved = await saveDevicePreferences({ meetingSecondPass: { onComputer: next } })
      setSecondPass(saved.meetingSecondPass?.onComputer ?? next)
    } catch {
      setSecondPass(!next)
      setError('No se pudo guardar la preferencia.')
    }
  }

  return (
    <SettingsCard>
      <SettingsRow
        label="Mantener Notia activo en segundo plano"
        description={android
          ? 'Notia sigue abierto con una notificación fija: abre al instante y sincroniza aunque cierres la ventana. Usa algo más de batería.'
          : 'Notia corre como servicio en esta computadora aunque cierres la ventana: Telegram, la sincronización y las transcripciones siguen, y la ventana abre al instante. Se aplica al volver a abrir Notia.'}
        htmlFor="notia-keep-running"
        inline
      >
        <SettingsSwitch
          id="notia-keep-running"
          label="Mantener Notia activo en segundo plano"
          checked={keepRunning ?? false}
          disabled={keepRunning === null}
          onChange={change}
        />
      </SettingsRow>
      {android ? <SettingsRow
        label="Backend en un proceso aparte (experimental)"
        description="El backend corre en su propio proceso y la ventana solo dibuja: cerrar o recrear la ventana no corta la sincronización ni una transcripción. Se aplica al volver a abrir Notia."
        htmlFor="notia-separate-process"
        inline
      >
        <SettingsSwitch
          id="notia-separate-process"
          label="Backend en un proceso aparte (experimental)"
          checked={separateProcess ?? false}
          disabled={separateProcess === null || keepRunning === null}
          onChange={changeSeparateProcess}
        />
      </SettingsRow> : null}
      {android ? <SettingsRow
        label="Mejorar las reuniones en la computadora"
        description="Al terminar una reunión grabada acá, su audio queda en la biblioteca y la computadora que atiende los servicios la vuelve a transcribir con más precisión. El resultado llega como una nota «transcripción mejorada». Usa espacio mientras espera."
        htmlFor="notia-meeting-second-pass"
        inline
      >
        <SettingsSwitch
          id="notia-meeting-second-pass"
          label="Mejorar las reuniones en la computadora"
          checked={secondPass ?? true}
          disabled={secondPass === null}
          onChange={(next) => void changeSecondPass(next)}
        />
      </SettingsRow> : null}
      {error ? <p className="notia-settings-note" role="alert">{error}</p> : null}
    </SettingsCard>
  )
}
