/**
 * Single entry point from the interface to the Rust backend.
 *
 * Every command and event of the application goes through here; nothing
 * else in the interface talks to the host. The app window uses Tauri IPC; a
 * browser uses the remote transport of a headless server, and the published
 * Task Manager the transport of its publication. The bootstrap installs the
 * right one before the interface renders.
 */
import { tauriTransport } from './tauriTransport'
import type { BackendKind, BackendPlatform, BackendTransport, Unsubscribe } from './types'

export type { BackendKind, BackendPlatform, BackendTransport, Unsubscribe } from './types'

let transport: BackendTransport = tauriTransport

/** Replaces the transport; only the bootstrap calls it, before rendering. */
export function installBackendTransport(next: BackendTransport): void {
  transport = next
}

/** How long a read waits for the backend before the view shows an error. */
export const READ_TIMEOUT_MS = 30_000

/**
 * Commands that only read (views, dashboards, lists, states). Their timeout
 * is safe: retrying a read changes nothing. Writes, transfers, the
 * assistant, voice and pickers wait as long as the backend works.
 */
const READ_COMMAND =
  /(?:^|_)(?:view|dashboard|status|list|lists|get|read|catalog|overview|movements|products|history|snapshot|search|grid|detail|settings|preferences|targets|suggestions|runs|thinking|report|capabilities|chats)(?:_|$)/

export function isReadCommand(command: string): boolean {
  return READ_COMMAND.test(command)
}

/** Rejection of a read that did not answer in time (a backend error). */
export function timeoutError(command: string) {
  return {
    code: 'timeout',
    message: 'Notia tardó demasiado en responder. Probá de nuevo.',
    retryable: true,
    command,
  }
}

/** Runs a backend command and resolves with its result or rejects with its error. */
export function callBackend<T = unknown>(command: string, args?: Record<string, unknown>): Promise<T> {
  const call = transport.call<T>(command, args)
  if (!isReadCommand(command)) return call
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => reject(timeoutError(command)), READ_TIMEOUT_MS)
    call.then(
      (value) => {
        clearTimeout(timer)
        resolve(value)
      },
      (error: unknown) => {
        clearTimeout(timer)
        reject(error)
      },
    )
  })
}

/** Listens to a backend event; resolves with the function that stops listening. */
export function subscribeBackend<T = unknown>(event: string, handler: (payload: T) => void): Promise<Unsubscribe> {
  return transport.subscribe<T>(event, handler)
}

/** URL the interface can load to show a file of the library. */
export function backendFileUrl(path: string): string {
  return transport.fileUrl(path)
}

export function backendKind(): BackendKind {
  return transport.kind
}

/** Operating system of the backend (the server's, for a remote client). */
export function backendPlatform(): BackendPlatform {
  return transport.platform()
}

/** Whether the backend offers `command` here (to hide what cannot work). */
export function backendSupports(command: string): boolean {
  return transport.supports(command)
}
