// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

const fetchSyncConflicts = vi.fn()
const dismissSyncConflict = vi.fn()
vi.mock('../../../services/connection/connectionRuntime', () => ({
  COPY_SYNC_EVENT: 'notia:copy-sync',
  fetchSyncConflicts: (libraryId: string) => fetchSyncConflicts(libraryId),
  dismissSyncConflict: (libraryId: string, item: unknown) => dismissSyncConflict(libraryId, item),
}))
vi.mock('../../../services/transport', () => ({
  subscribeBackend: () => Promise.resolve(() => undefined),
}))

import { SyncConflictsSection } from './SyncConflictsSection'

const item = { kind: 'file', id: 'c1', title: 'nota.md cambió en los dos lados', detail: 'La otra está en «nota (conflicto)».', atMs: 1_700_000_000_000 }

describe('SyncConflictsSection', () => {
  afterEach(cleanup)

  it('lists the conflicts and dismisses one', async () => {
    fetchSyncConflicts.mockResolvedValueOnce({ items: [item] })
    dismissSyncConflict.mockResolvedValueOnce({ items: [] })
    render(<SyncConflictsSection libraryId="lib-1" />)
    await screen.findByText('nota.md cambió en los dos lados')
    fireEvent.click(screen.getByRole('button', { name: 'Listo' }))
    await waitFor(() => expect(dismissSyncConflict).toHaveBeenCalledWith('lib-1', item))
    await waitFor(() => expect(screen.queryByText('nota.md cambió en los dos lados')).toBeNull())
  })

  it('shows nothing without conflicts', async () => {
    fetchSyncConflicts.mockResolvedValueOnce({ items: [] })
    const { container } = render(<SyncConflictsSection libraryId="lib-1" />)
    await waitFor(() => expect(container.textContent).toBe(''))
  })
})
