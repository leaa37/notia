import type { Unsubscribe } from '../transport'

/*
 * A chat whose turns run in Rust behind an HTTP server that streams them:
 * the page runs the app's chat client (`startChatTurn`), and its three
 * commands go to the server. `stream` runs the turn and answers, line by
 * line, with the events the app's window would receive and the turn's end;
 * `answer` and `cancel` answer or stop it. The server decides the user, the
 * context and the tools. The published Task Manager and the wiki's Owner
 * use it, each with its own routes.
 */

export const STREAMED_CHAT_COMMANDS: ReadonlySet<string> = new Set(['ai_chat_send', 'ai_chat_answer', 'ai_chat_cancel'])

interface StreamLine {
  type?: unknown
  name?: unknown
  payload?: unknown
  outcome?: unknown
  error?: unknown
  message?: unknown
}

/** What `startChatTurn` sends to `ai_chat_send`, as far as a channel reads it. */
export interface StreamedTurnPayload {
  requestId?: unknown
  message?: unknown
  chat?: { kind?: unknown; messages?: unknown }
  /** The turn's temporary context, as the page sent it. */
  context?: unknown
  answer?: unknown
}

export interface StreamedChatRoutes {
  stream: string
  answer: string
  cancel: string
  /** The body of `stream` for a turn. */
  streamBody: (payload: StreamedTurnPayload) => unknown
}

export interface StreamedChatChannel {
  call<T>(command: string, args: Record<string, unknown>): Promise<T>
  subscribe<T>(event: string, handler: (payload: T) => void): Unsubscribe
}

/** The error a line or a reply carries, as the chat client reads it. */
function lineError(line: StreamLine): unknown {
  if (line.error && typeof line.error === 'object') return line.error
  return new Error(typeof line.message === 'string' ? line.message : 'No se pudo completar el chat de IA.')
}

async function replyError(response: Response, fallback: string): Promise<Error> {
  const body: unknown = await response.json().catch(() => null)
  const message = body && typeof body === 'object' && 'error' in body && typeof body.error === 'string' ? body.error : fallback
  return new Error(message)
}

export function createStreamedChatChannel(
  routes: StreamedChatRoutes,
  fetchImpl: typeof fetch = (input, init) => fetch(input, init),
): StreamedChatChannel {
  const listeners = new Map<string, Set<(payload: unknown) => void>>()
  const emit = (name: string, payload: unknown) => listeners.get(name)?.forEach((listener) => listener(payload))

  const post = (route: string, body: unknown) => fetchImpl(route, {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'content-type': 'application/json', accept: 'application/x-ndjson' },
    body: JSON.stringify(body),
  })

  const send = async (payload: StreamedTurnPayload): Promise<unknown> => {
    const response = await post(routes.stream, routes.streamBody(payload))
    if (!response.ok || !response.body) throw await replyError(response, 'No se pudo contactar al chat de IA.')
    const reader = response.body.getReader()
    const decoder = new TextDecoder()
    let pending = ''
    let outcome: unknown = undefined
    let failure: unknown = undefined
    const read = (text: string) => {
      if (!text.trim()) return
      const line = JSON.parse(text) as StreamLine
      if (line.type === 'event' && typeof line.name === 'string') emit(line.name, line.payload)
      else if (line.type === 'done') outcome = line.outcome
      else if (line.type === 'error') failure = lineError(line)
    }
    try {
      while (true) {
        const { done, value } = await reader.read()
        pending += decoder.decode(value, { stream: !done })
        const lines = pending.split('\n')
        pending = lines.pop() ?? ''
        lines.forEach(read)
        if (done) break
      }
      read(pending)
    } finally {
      reader.releaseLock()
    }
    if (failure !== undefined) throw failure
    if (outcome === undefined) throw new Error('El chat de IA se cortó antes de responder.')
    return outcome
  }

  const control = async (route: string, body: unknown, fallback: string) => {
    const response = await post(route, body)
    if (!response.ok) throw await replyError(response, fallback)
    return null
  }

  return {
    async call<T>(command: string, args: Record<string, unknown>): Promise<T> {
      const payload = (args.payload ?? {}) as StreamedTurnPayload
      if (command === 'ai_chat_send') return send(payload) as Promise<T>
      if (command === 'ai_chat_answer') {
        return control(routes.answer, { requestId: payload.requestId, answer: payload.answer }, 'No se pudo responder la consulta.') as Promise<T>
      }
      if (command === 'ai_chat_cancel') {
        return control(routes.cancel, { requestId: payload.requestId }, 'No se pudo cancelar la consulta.') as Promise<T>
      }
      throw new Error(`Este chat no ofrece ${command}.`)
    },
    subscribe<T>(event: string, handler: (payload: T) => void): Unsubscribe {
      const listener = handler as (payload: unknown) => void
      const set = listeners.get(event) ?? new Set()
      set.add(listener)
      listeners.set(event, set)
      return () => {
        set.delete(listener)
      }
    },
  }
}
