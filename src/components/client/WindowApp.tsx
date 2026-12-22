import { lazy, Suspense, useEffect, useState } from 'react'
import { fetchConnection, type ConnectionView } from '../../services/connection/connectionRuntime'
import { startWindowBootstrap, takeBootstrapPart, takeBootstrapSnapshot } from '../../services/runtime/windowBootstrap'
import { connectToDaemonIfAny } from '../../services/window/daemonBackend'

const loadApp = () => import('../../App')
const loadClientApp = () => import('./ClientApp').then((module) => ({ default: module.ClientApp }))
const App = lazy(loadApp)
const ClientApp = lazy(loadClientApp)

/** The window's last mode, only to start loading its code early. */
const LAST_MODE_KEY = 'notia.window.lastMode'

function readLastMode(): string | null {
  try {
    return window.localStorage.getItem(LAST_MODE_KEY)
  } catch {
    return null
  }
}

function rememberMode(mode: 'host' | 'client'): void {
  try {
    window.localStorage.setItem(LAST_MODE_KEY, mode)
  } catch {
    // Only a head start: without storage the code loads after the answer.
  }
}

/**
 * Entry of the app window. A host (or a device with its own library) opens
 * the app; a client first reaches its host. The backend keeps the mode.
 */
export function WindowApp() {
  const [connection, setConnection] = useState<ConnectionView | 'host' | null>(null)

  useEffect(() => {
    let active = true
    // The code of the window loads while the backend answers, instead of after.
    void (readLastMode() === 'client' ? loadClientApp() : loadApp()).catch(() => undefined)
    // With a daemon, the backend is reached there before anything is asked.
    connectToDaemonIfAny()
      .catch(() => false)
      .then(() => {
        // Mode, catalog and sign-in come in one answer; the mode is used here.
        startWindowBootstrap()
        // What the last start showed paints now; the answer corrects it.
        const shown = takeBootstrapSnapshot<ConnectionView>('connection')
        if (shown && active) setConnection(shown.mode === 'client' ? shown : 'host')
        return takeBootstrapPart<ConnectionView>('connection')
      })
      .then((view) => view ?? fetchConnection())
      .then((view) => {
        rememberMode(view.mode === 'client' ? 'client' : 'host')
        if (active) setConnection(view.mode === 'client' ? view : 'host')
      })
      // Without an answer the window opens its own library, as before; one
      // already painted from the snapshot stays.
      .catch(() => { if (active) setConnection((current) => current ?? 'host') })
    return () => { active = false }
  }, [])

  if (connection === null) return null
  return (
    <Suspense fallback={null}>
      {connection === 'host' ? <App /> : <ClientApp initial={connection} />}
    </Suspense>
  )
}
