import { subscribeBackend, type Unsubscribe } from '../transport'

/**
 * Rows a sync brought into this device's database (a copy that took the
 * host's changes, or a host that took a copy's): `{ tables }`, empty when
 * the backend does not know which. Emitted by `host_mirror::announce_tables`.
 */
export const DATA_CHANGED_EVENT = 'notia:data-changed'

function touches(payload: unknown, prefixes: readonly string[]): boolean {
  const tables = payload && typeof payload === 'object' && 'tables' in payload ? (payload as { tables: unknown }).tables : null
  if (!Array.isArray(tables) || tables.length === 0) return true
  return tables.some((table) => typeof table === 'string' && prefixes.some((prefix) => table.startsWith(prefix)))
}

/** Calls `listener` when a sync changed rows of a table starting with one of `prefixes`. */
export function subscribeToSyncedTables(prefixes: readonly string[], listener: () => void): Promise<Unsubscribe> {
  return subscribeBackend(DATA_CHANGED_EVENT, (payload: unknown) => {
    if (touches(payload, prefixes)) listener()
  })
}
