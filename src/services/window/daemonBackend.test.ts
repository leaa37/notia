// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.fn()
vi.mock('@tauri-apps/api/core', () => ({ invoke: (...args: unknown[]) => invoke(...args) }))
vi.mock('./windowRuntime', () => ({ hasHostWindow: () => true }))

type Handler = (payload: unknown) => void
const handlers = new Map<string, Handler>()
vi.mock('../transport/remoteTransport', () => ({
  createRemoteTransport: () => ({
    kind: 'remote',
    platform: () => 'android',
    call: vi.fn(),
    subscribe: (event: string, handler: Handler) => {
      handlers.set(event, handler)
      return Promise.resolve(() => undefined)
    },
    fileUrl: (path: string) => path,
    supports: () => true,
  }),
}))
vi.mock('../transport', () => ({ installBackendTransport: vi.fn() }))

import { connectToDaemonIfAny } from './daemonBackend'

const link = { url: 'http://127.0.0.1:4100', token: 'secreto' }

function fetchMock() {
  return vi.fn(async (input: RequestInfo | URL, _init?: RequestInit) => {
    void _init
    const url = String(input)
    if (url.endsWith('/api/capabilities')) {
      return new Response(JSON.stringify({ protocolVersion: 1, platform: 'android', commands: [], localOnlyCommands: [] }))
    }
    return new Response(JSON.stringify({ ok: true }))
  })
}

afterEach(() => {
  invoke.mockReset()
  handlers.clear()
})

describe('connectToDaemonIfAny', () => {
  it('runs the native calls the backend process asks for, once, and answers them', async () => {
    invoke.mockImplementation(async (command: string, args?: { command?: string }) => {
      if (command === 'window_backend') return link
      if (command === 'window_native' && args?.command === 'pickDirectoryTree') return { uri: 'content://x/tree/y' }
      throw 'No hay huella.'
    })
    const fetch = fetchMock()
    expect(await connectToDaemonIfAny(fetch as unknown as typeof globalThis.fetch)).toBe(true)
    const native = handlers.get('daemon-native')
    expect(native).toBeDefined()

    native?.({ id: 7, plugin: 'DirectoryPickerPlugin', command: 'pickDirectoryTree', payload: {} })
    native?.({ id: 7, plugin: 'DirectoryPickerPlugin', command: 'pickDirectoryTree', payload: {} })
    native?.({ id: 8, plugin: 'BiometricPlugin', command: 'unlock', payload: { libraryId: 'a' } })
    await vi.waitFor(() => expect(fetch.mock.calls.filter(([url]) => String(url).endsWith('/api/daemon/native'))).toHaveLength(2))

    const answers = fetch.mock.calls
      .filter(([url]) => String(url).endsWith('/api/daemon/native'))
      .map(([, init]) => JSON.parse(String((init as RequestInit).body)))
    expect(answers).toContainEqual({ id: 7, result: { uri: 'content://x/tree/y' } })
    expect(answers).toContainEqual({ id: 8, error: 'No hay huella.' })
    expect(invoke).toHaveBeenCalledWith('window_native', { plugin: 'BiometricPlugin', command: 'unlock', payload: { libraryId: 'a' } })
    const headers = (fetch.mock.calls.find(([url]) => String(url).endsWith('/api/daemon/native'))?.[1] as RequestInit).headers
    expect(headers).toMatchObject({ 'x-notia-token': 'secreto' })
  })

  it('keeps the window on its own backend when there is none', async () => {
    invoke.mockResolvedValue(null)
    expect(await connectToDaemonIfAny(fetchMock() as unknown as typeof globalThis.fetch)).toBe(false)
    expect(handlers.size).toBe(0)
  })
})
