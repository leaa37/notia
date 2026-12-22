import { afterEach, describe, expect, it, vi } from 'vitest'
import { callBackend, installBackendTransport, isReadCommand, READ_TIMEOUT_MS } from './index'
import { tauriTransport } from './tauriTransport'
import type { BackendTransport } from './types'

function transportAnswering(call: BackendTransport['call']): BackendTransport {
  return { ...tauriTransport, call }
}

describe('callBackend', () => {
  afterEach(() => {
    vi.useRealTimers()
    installBackendTransport(tauriTransport)
  })

  it('classifies reads and leaves writes without a timeout', () => {
    expect(isReadCommand('gym_view')).toBe(true)
    expect(isReadCommand('finance_overview')).toBe(true)
    expect(isReadCommand('agenda_get_view')).toBe(true)
    expect(isReadCommand('library_read_directory')).toBe(true)
    expect(isReadCommand('library_write_document')).toBe(false)
    expect(isReadCommand('ai_chat_send')).toBe(false)
    expect(isReadCommand('meeting_media_chunk')).toBe(false)
    expect(isReadCommand('client_open')).toBe(false)
  })

  it('rejects a read that never answers with a retryable timeout', async () => {
    vi.useFakeTimers()
    installBackendTransport(transportAnswering(() => new Promise(() => undefined)))
    const pending = callBackend('gym_view')
    const settled = expect(pending).rejects.toMatchObject({ code: 'timeout', retryable: true })
    await vi.advanceTimersByTimeAsync(READ_TIMEOUT_MS + 1)
    await settled
  })

  it('keeps the answer and the error of the backend', async () => {
    installBackendTransport(transportAnswering(<T,>() => Promise.resolve(7 as T)))
    await expect(callBackend('gym_view')).resolves.toBe(7)
    installBackendTransport(transportAnswering(() => Promise.reject({ code: 'storage' })))
    await expect(callBackend('gym_view')).rejects.toEqual({ code: 'storage' })
  })
})
