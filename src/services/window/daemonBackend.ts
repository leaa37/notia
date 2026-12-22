import { invoke } from '@tauri-apps/api/core'
import { installBackendTransport } from '../transport'
import { createRemoteTransport, type RemoteCapabilities } from '../transport/remoteTransport'
import type { BackendTransport } from '../transport/types'
import { hasHostWindow } from './windowRuntime'

interface DaemonLink {
  url: string
  token: string
}

/**
 * With «Mantener Notia activo en segundo plano» on a computer, the
 * application runs in its daemon (`notia --daemon`), and with «Backend en
 * un proceso aparte» on Android in its own process; this window is its
 * client: the backend is reached on 127.0.0.1 with the daemon's token
 * instead of the window's IPC. Returns whether the window uses a daemon.
 * The window's host decides it (`window_backend`); nothing changes here
 * when there is none.
 */
export async function connectToDaemonIfAny(fetchImpl: typeof fetch = (input, init) => fetch(input, init)): Promise<boolean> {
  if (!hasHostWindow()) return false
  let link: DaemonLink | null
  try {
    link = await invoke<DaemonLink | null>('window_backend')
  } catch {
    return false
  }
  if (!link) return false
  const response = await fetchImpl(`${link.url}/api/capabilities`, { headers: { 'x-notia-token': link.token } }).catch(() => null)
  if (!response?.ok) return false
  const capabilities = (await response.json().catch(() => null)) as RemoteCapabilities | null
  if (!capabilities) return false
  const transport = createRemoteTransport({
    capabilities,
    baseUrl: link.url,
    token: link.token,
    fetchImpl,
    // A daemon that restarted has another token: the window asks again.
    onSessionExpired: () => window.location.reload(),
  })
  installBackendTransport(transport)
  await showDaemonPickers(transport, link, fetchImpl)
  await runNativeCalls(transport, link, fetchImpl)
  return true
}

/** A picker the daemon asks its window to show (Rust `daemon_dialogs`). */
interface DaemonDialogRequest {
  id: number
  kind: 'folder' | 'file'
  title: string | null
  filters: Array<{ name: string; extensions: string[] }>
}

/**
 * The daemon has no window: when one of its commands needs a folder or a
 * file, this window shows its native picker and sends back the path. Title
 * and filters come from the daemon.
 */
async function showDaemonPickers(transport: BackendTransport, link: DaemonLink, fetchImpl: typeof fetch): Promise<void> {
  const shown = new Set<number>()
  await transport.subscribe<DaemonDialogRequest>('daemon-dialog', (request) => {
    // A reconnection replays the events it missed; each picker opens once.
    if (shown.has(request.id)) return
    shown.add(request.id)
    void invoke<string | null>('window_pick', { kind: request.kind, title: request.title, filters: request.filters })
      .catch(() => null)
      .then((path) => fetchImpl(`${link.url}/api/daemon/dialog`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'x-notia-token': link.token },
        body: JSON.stringify({ id: request.id, path }),
      }))
      .catch(() => undefined)
  })
}

/** A call of a native plugin the Android backend process asks this window to run. */
interface NativeCallRequest {
  id: number
  plugin: string
  command: string
  payload: unknown
}

/**
 * Android's backend process has no screen: the calls of its native plugins
 * that need one (folder picker, fingerprint, permissions, opening the
 * browser, the clipboard) run in this window's plugins (`window_native`)
 * and the answer goes back as it came. Rust decides which calls come here.
 */
async function runNativeCalls(transport: BackendTransport, link: DaemonLink, fetchImpl: typeof fetch): Promise<void> {
  const answered = new Set<number>()
  await transport.subscribe<NativeCallRequest>('daemon-native', (request) => {
    if (answered.has(request.id)) return
    answered.add(request.id)
    void invoke<unknown>('window_native', { plugin: request.plugin, command: request.command, payload: request.payload })
      .then((result) => ({ id: request.id, result }), (error: unknown) => ({ id: request.id, error: nativeError(error) }))
      .then((answer) => fetchImpl(`${link.url}/api/daemon/native`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', 'x-notia-token': link.token },
        body: JSON.stringify(answer),
      }))
      .catch(() => undefined)
  })
}

function nativeError(error: unknown): string {
  if (typeof error === 'string' && error.trim()) return error
  if (error instanceof Error && error.message) return error.message
  return 'La acción nativa falló.'
}

/**
 * The log of this window's own process when the backend runs in another
 * (`window_log`); empty when they share one or there is no window host.
 */
export async function windowLogIfSeparate(): Promise<string[]> {
  if (!hasHostWindow()) return []
  try {
    return await invoke<string[]>('window_log')
  } catch {
    return []
  }
}
