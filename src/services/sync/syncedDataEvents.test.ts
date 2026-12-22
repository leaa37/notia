import { describe, expect, it, vi } from 'vitest'

const handlers: Array<(payload: unknown) => void> = []
vi.mock('../transport', () => ({
  subscribeBackend: (_event: string, handler: (payload: unknown) => void) => {
    handlers.push(handler)
    return Promise.resolve(() => undefined)
  },
}))

import { subscribeToSyncedTables } from './syncedDataEvents'

describe('subscribeToSyncedTables', () => {
  it('calls the listener only for its tables, or when the tables are unknown', async () => {
    const listener = vi.fn()
    await subscribeToSyncedTables(['gym_'], listener)
    const handler = handlers[handlers.length - 1]
    handler({ tables: ['finance_accounts'] })
    expect(listener).not.toHaveBeenCalled()
    handler({ tables: ['finance_accounts', 'gym_workouts'] })
    expect(listener).toHaveBeenCalledTimes(1)
    handler({ tables: [] })
    expect(listener).toHaveBeenCalledTimes(2)
  })
})
