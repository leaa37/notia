import { callBackend } from '../transport'

/**
 * The window's first screen in one answer (`app_bootstrap`): the device's
 * mode, the library catalog and the sign-in state of the selected library.
 * Each part is handed out once, to the first one that asks for it; later
 * reads (a reload, another library) go to the backend as usual. A part the
 * backend could not give is `null`, and its consumer asks for it itself.
 */
interface WindowBootstrap {
  connection: unknown
  catalog: unknown
  auth: unknown
}

type Part = keyof WindowBootstrap

let pending: Promise<WindowBootstrap | null> | null = null
const taken = new Set<Part>()
const snapshotTaken = new Set<Part>()

/**
 * The last answer, kept in WebView storage so the next start paints at once
 * and corrects itself when the real answer arrives. The backend stays the
 * source: the snapshot is only what was on screen. The sign-in state is
 * kept only for a library without a password, and never the remembered
 * user name or password.
 */
const SNAPSHOT_KEY = 'notia.window.bootstrapSnapshot'

function storage(): Storage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage
  } catch {
    return null
  }
}

function openAuth(auth: unknown): unknown {
  if (!auth || typeof auth !== 'object') return null
  const { state, libraryId, libraryName } = auth as { state?: unknown; libraryId?: unknown; libraryName?: unknown }
  if (state !== 'none') return null
  return { state, libraryId: libraryId ?? null, libraryName: libraryName ?? null, remembered: null, sessionRemembered: false }
}

function rememberSnapshot(bootstrap: WindowBootstrap): void {
  const snapshot: WindowBootstrap = { connection: bootstrap.connection, catalog: bootstrap.catalog, auth: openAuth(bootstrap.auth) }
  try {
    storage()?.setItem(SNAPSHOT_KEY, JSON.stringify(snapshot))
  } catch {
    // Only a head start for the next start.
  }
}

/**
 * The part as the last start received it, once per start; `null` without a
 * snapshot. Whoever paints with it replaces it with `takeBootstrapPart`.
 */
export function takeBootstrapSnapshot<T>(part: Part): T | null {
  if (snapshotTaken.has(part)) return null
  snapshotTaken.add(part)
  try {
    const text = storage()?.getItem(SNAPSHOT_KEY)
    const value = text ? (JSON.parse(text) as Partial<WindowBootstrap>)[part] : null
    return value === undefined || value === null ? null : (value as T)
  } catch {
    return null
  }
}

/** Starts asking once; the window calls it as soon as it mounts. */
export function startWindowBootstrap(): void {
  pending ??= callBackend<WindowBootstrap>('app_bootstrap')
    .then((bootstrap) => {
      if (bootstrap) rememberSnapshot(bootstrap)
      return bootstrap
    })
    .catch(() => null)
}

/** The part, the first time it is asked for after `startWindowBootstrap`; otherwise `null`. */
export async function takeBootstrapPart<T>(part: Part): Promise<T | null> {
  if (!pending || taken.has(part)) return null
  taken.add(part)
  const bootstrap = await pending
  const value = bootstrap?.[part]
  return value === undefined || value === null ? null : (value as T)
}

/** Only for tests: forgets the answer. */
export function resetWindowBootstrap(): void {
  pending = null
  taken.clear()
  snapshotTaken.clear()
}
