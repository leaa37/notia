import { afterEach, describe, expect, it, vi } from 'vitest'

const callBackend = vi.fn()
vi.mock('../transport', () => ({ callBackend: (command: string) => callBackend(command) }))

import { resetWindowBootstrap, startWindowBootstrap, takeBootstrapPart, takeBootstrapSnapshot } from './windowBootstrap'

function memoryStorage(): Storage {
  const items = new Map<string, string>()
  return {
    get length() { return items.size },
    clear: () => items.clear(),
    getItem: (key) => items.get(key) ?? null,
    key: (index) => [...items.keys()][index] ?? null,
    removeItem: (key) => { items.delete(key) },
    setItem: (key, value) => { items.set(key, value) },
  }
}

describe('windowBootstrap', () => {
  afterEach(() => {
    resetWindowBootstrap()
    callBackend.mockReset()
    vi.unstubAllGlobals()
  })

  it('the next start paints with the last answer, without any password', async () => {
    vi.stubGlobal('localStorage', memoryStorage())
    const auth = { state: 'unlocked', libraryId: 'a', libraryName: 'A', remembered: { username: 'owner', password: 'secreto' }, sessionRemembered: true }
    callBackend.mockResolvedValueOnce({ connection: { mode: 'host' }, catalog: { initialized: true }, auth })
    startWindowBootstrap()
    await takeBootstrapPart('connection')
    resetWindowBootstrap()
    expect(takeBootstrapSnapshot('connection')).toEqual({ mode: 'host' })
    expect(takeBootstrapSnapshot('connection')).toBeNull()
    expect(takeBootstrapSnapshot('catalog')).toEqual({ initialized: true })
    // A library with a password is checked by the backend every start.
    expect(takeBootstrapSnapshot('auth')).toBeNull()
    expect(localStorage.getItem('notia.window.bootstrapSnapshot')).not.toContain('secreto')
  })

  it('keeps the sign-in state of a library without a password', async () => {
    vi.stubGlobal('localStorage', memoryStorage())
    const auth = { state: 'none', libraryId: 'a', libraryName: 'A', remembered: null, sessionRemembered: false }
    callBackend.mockResolvedValueOnce({ connection: { mode: 'host' }, catalog: null, auth })
    startWindowBootstrap()
    await takeBootstrapPart('auth')
    resetWindowBootstrap()
    expect(takeBootstrapSnapshot('auth')).toEqual(auth)
  })

  it('asks once and hands each part out once', async () => {
    callBackend.mockResolvedValueOnce({ connection: { mode: 'host' }, catalog: { libraries: [] }, auth: null })
    startWindowBootstrap()
    startWindowBootstrap()
    expect(callBackend).toHaveBeenCalledTimes(1)
    expect(await takeBootstrapPart('connection')).toEqual({ mode: 'host' })
    expect(await takeBootstrapPart('connection')).toBeNull()
    expect(await takeBootstrapPart('catalog')).toEqual({ libraries: [] })
    expect(await takeBootstrapPart('auth')).toBeNull()
  })

  it('without the answer every part is asked on its own', async () => {
    expect(await takeBootstrapPart('catalog')).toBeNull()
    callBackend.mockRejectedValueOnce(new Error('sin backend'))
    startWindowBootstrap()
    expect(await takeBootstrapPart('connection')).toBeNull()
  })
})
