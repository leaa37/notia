import { afterEach, describe, expect, it, vi } from 'vitest'

const { callBackend } = vi.hoisted(() => ({ callBackend: vi.fn() }))

vi.mock('../transport', () => ({ callBackend }))

import { addLibraryToCatalog } from './libraryStorage'

afterEach(() => {
  callBackend.mockReset()
})

describe('addLibraryToCatalog', () => {
  it('asks the backend to store and select the picked folder and returns its catalog', async () => {
    const stored = { id: 'lib-1', name: 'Notas', path: '/home/notas' }
    callBackend.mockResolvedValueOnce({
      library: stored,
      catalog: { libraries: [stored], selectedLibraryId: 'lib-1', initialized: true },
    })

    await expect(addLibraryToCatalog({ id: 'lib-1', name: 'Notas', path: '/home/notas' })).resolves.toEqual({
      library: stored,
      catalog: { libraries: [stored], selectedLibraryId: 'lib-1' },
    })
    expect(callBackend).toHaveBeenCalledWith('backend_add_library', {
      library: { id: 'lib-1', name: 'Notas', path: '/home/notas' },
    })
  })
})
