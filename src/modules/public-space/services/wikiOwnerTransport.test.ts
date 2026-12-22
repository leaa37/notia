import { afterEach, describe, expect, it, vi } from 'vitest'
import { wikiOwnerTransport } from './wikiOwnerTransport'

function stream(lines: unknown[]): Response {
  const text = lines.map((line) => JSON.stringify(line)).join('\n')
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new TextEncoder().encode(text))
      controller.close()
    },
  })
  return new Response(body, { status: 200, headers: { 'content-type': 'application/x-ndjson' } })
}

describe('the wiki transport', () => {
  afterEach(() => vi.unstubAllGlobals())

  it('runs the AI chat through the wiki server, naming only the open page', async () => {
    const fetchMock = vi.fn(async () => stream([
      { type: 'event', name: 'notia:backend-event', payload: { requestId: 'r1', sequence: 1, event: { type: 'assistant-delta', delta: 'Li' } } },
      { type: 'done', outcome: { answer: 'Listo', dataChanged: true } },
    ]))
    vi.stubGlobal('fetch', fetchMock)
    const seen: unknown[] = []
    const unsubscribe = await wikiOwnerTransport.subscribe('notia:backend-event', (payload) => seen.push(payload))

    const outcome = await wikiOwnerTransport.call('ai_chat_send', {
      payload: { requestId: 'r1', message: 'Revisá', context: 'Wiki/uno.md', chat: { kind: 'transient', messages: [{ role: 'user', content: 'antes' }] } },
    })
    unsubscribe()

    expect(outcome).toEqual({ answer: 'Listo', dataChanged: true })
    expect(seen).toHaveLength(1)
    const [route, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(route).toBe('/api/owner/assistant/stream')
    // The server keeps the conversation: the page sends no history.
    expect(JSON.parse(String(init.body))).toEqual({ requestId: 'r1', message: 'Revisá', page: 'Wiki/uno.md' })
  })

  it('answers and cancels a turn on the wiki routes, and refuses the rest of the backend', async () => {
    const fetchMock = vi.fn(async () => new Response('{"ok":true}', { status: 200 }))
    vi.stubGlobal('fetch', fetchMock)
    await wikiOwnerTransport.call('ai_chat_answer', { payload: { requestId: 'r1', answer: { type: 'clarification', answer: 'Sí' } } })
    await wikiOwnerTransport.call('ai_chat_cancel', { payload: { requestId: 'r1' } })
    expect(fetchMock.mock.calls.map((call) => (call as unknown as [string])[0])).toEqual(['/api/owner/assistant/answer', '/api/owner/assistant/cancel'])
    expect(wikiOwnerTransport.supports?.('ai_chat_send')).toBe(true)
    expect(wikiOwnerTransport.supports?.('library_write_document')).toBe(false)
    await expect(wikiOwnerTransport.call('library_write_document', {})).rejects.toThrow('La wiki no ofrece esa operación.')
  })
})
