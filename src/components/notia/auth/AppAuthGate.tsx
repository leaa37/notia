import { useCallback, useEffect, useState, type ReactNode } from 'react'
import { useAppSelector } from '../../../store/hooks'
import { selectTheme } from '../../../features/preferences/preferencesSelectors'
import { themeShellClass } from '../../../services/preferences/themeStorage'
import { selectSelectedLibraryId } from '../../../features/library/librarySelectors'
import { useLibraryCatalogPersistence } from '../hooks/useLibraryCatalogPersistence'
import { hasHostWindow } from '../../../services/window/windowRuntime'
import {
  APP_AUTH_CHANGED_EVENT,
  authErrorMessage,
  fetchAppAuthStatus,
  type AppAuthStatus,
} from '../../../services/auth/appAuthRuntime'
import { LoginScreen } from './LoginScreen'
import { takeBootstrapPart, takeBootstrapSnapshot } from '../../../services/runtime/windowBootstrap'

/**
 * Shows the Owner's sign-in window while the selected library is locked
 * (its configuration is encrypted with the Owner's password) and the app
 * once it is open. The catalog is loaded and saved here, so switching to a
 * locked library keeps the selection while the app is not shown.
 */
export function AppAuthGate({ children }: { children: ReactNode }) {
  useLibraryCatalogPersistence()
  const catalogLoaded = useAppSelector((state) => state.library.catalogLoaded)
  const selectedLibraryId = useAppSelector(selectSelectedLibraryId)
  const theme = useAppSelector(selectTheme)
  // A library without a password opens with what the last start saw; the
  // backend's answer replaces it (the snapshot keeps only that case).
  const [status, setStatus] = useState<AppAuthStatus | null>(() => takeBootstrapSnapshot<AppAuthStatus>('auth'))
  const [checkError, setCheckError] = useState<string | null>(null)

  const check = useCallback(async (libraryId: string | null) => {
    try {
      // The first check may come with the bootstrap answer, for the
      // selected library; any other library is asked as usual.
      const first = await takeBootstrapPart<AppAuthStatus>('auth')
      const usable = first && (libraryId === null || first.libraryId === libraryId)
      setStatus(usable ? first : await fetchAppAuthStatus(libraryId))
      setCheckError(null)
    } catch (error) {
      // The backend's reason, so the person (and support) can act on it.
      setCheckError(authErrorMessage(error, 'No se pudo revisar el inicio de sesión de la biblioteca.'))
    }
  }, [])

  useEffect(() => {
    if (!catalogLoaded) return
    void check(selectedLibraryId)
  }, [catalogLoaded, check, selectedLibraryId])

  useEffect(() => {
    const handle = () => { void check(selectedLibraryId) }
    window.addEventListener(APP_AUTH_CHANGED_EVENT, handle)
    return () => window.removeEventListener(APP_AUTH_CHANGED_EVENT, handle)
  }, [check, selectedLibraryId])

  const shellClass = `notia-app-shell ${themeShellClass(theme)}`
  // A status of another library than the selected one is being checked
  // again; meanwhile an open app stays mounted (its tabs are kept).
  const stale = Boolean(status && selectedLibraryId !== null && status.libraryId !== selectedLibraryId)

  if (status && !stale && (status.state === 'locked' || status.state === 'setup') && status.libraryId) {
    return (
      <div className={shellClass}>
        <LoginScreen
          key={status.libraryId}
          status={{ ...status, libraryId: status.libraryId }}
          canRemember={hasHostWindow()}
          onUnlocked={setStatus}
        />
      </div>
    )
  }
  if (status && (status.state === 'unlocked' || status.state === 'none')) {
    return <>{children}</>
  }
  return (
    <div className={shellClass}>
      <div className="notia-login-screen">
        {checkError ? (
          <main className="notia-login-card">
            <div className="notia-login-body">
              <div className="notia-login-heading">
                <h1>No se pudo abrir la biblioteca</h1>
                <p role="alert">{checkError}</p>
              </div>
              <div className="notia-login-actions">
                <button type="button" className="notia-login-primary" onClick={() => { void check(selectedLibraryId) }}>Reintentar</button>
              </div>
            </div>
          </main>
        ) : (
          <p className="notia-login-text" role="status">Abriendo Notia…</p>
        )}
      </div>
    </div>
  )
}
