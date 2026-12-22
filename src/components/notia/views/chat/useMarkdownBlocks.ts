import { useEffect, useMemo, useState } from 'react'
import { parseMarkdownBlocks, type ParsedBlock } from './chatMarkdownBlocks'

/** From this length the text is parsed in a Web Worker: opening a chat with
 * long answers, or an answer that streams for a while, no longer parses on
 * the main thread. Shorter texts parse in under a millisecond. */
export const LONG_MARKDOWN_CHARS = 4_000
/** Parsed long texts kept, so a message that renders again (a chat opened
 * again, a list that scrolls back) shows at once. */
const CACHE_LIMIT = 64

const parsed = new Map<string, ParsedBlock[]>()
const waiting = new Map<number, (blocks: ParsedBlock[]) => void>()
let worker: Worker | null | undefined
let nextId = 1

function remember(source: string, blocks: ParsedBlock[]): void {
  parsed.delete(source)
  parsed.set(source, blocks)
  if (parsed.size > CACHE_LIMIT) {
    const oldest = parsed.keys().next().value
    if (oldest !== undefined) parsed.delete(oldest)
  }
}

/** The worker, or `null` without one (tests, an old WebView, a failure). */
function markdownWorker(): Worker | null {
  if (worker !== undefined) return worker
  if (typeof Worker === 'undefined') return (worker = null)
  try {
    const created = new Worker(new URL('./chatMarkdown.worker.ts', import.meta.url), { type: 'module' })
    created.onmessage = (event: MessageEvent<{ id: number; blocks: ParsedBlock[] | null }>) => {
      const resolve = waiting.get(event.data.id)
      waiting.delete(event.data.id)
      resolve?.(event.data.blocks ?? [])
    }
    created.onerror = () => {
      // Without the worker every text parses here, as before.
      worker = null
      created.terminate()
      const pending = [...waiting.values()]
      waiting.clear()
      pending.forEach((resolve) => resolve([]))
    }
    return (worker = created)
  } catch {
    return (worker = null)
  }
}

function parseInWorker(source: string, current: Worker): Promise<ParsedBlock[]> {
  return new Promise((resolve) => {
    const id = nextId++
    waiting.set(id, (blocks) => {
      // A worker that failed answers empty: this text parses here instead.
      const result = blocks.length > 0 || !source.trim() ? blocks : parseMarkdownBlocks(source)
      remember(source, result)
      resolve(result)
    })
    current.postMessage({ id, source })
  })
}

/**
 * The blocks of `source`. A long text parses in the worker: until its first
 * answer this returns the blocks of the previous text of the same message
 * (an answer that keeps streaming) or `null` (nothing to show yet).
 */
export function useMarkdownBlocks(source: string): ParsedBlock[] | null {
  const long = source.length >= LONG_MARKDOWN_CHARS
  const current = long ? markdownWorker() : null
  const here = useMemo(() => (current ? null : parseMarkdownBlocks(source)), [current, source])
  const cached = current ? parsed.get(source) : undefined
  const [latest, setLatest] = useState<ParsedBlock[] | null>(null)

  useEffect(() => {
    if (!current || cached) return
    let alive = true
    void parseInWorker(source, current).then((blocks) => {
      if (alive) setLatest(blocks)
    })
    return () => {
      alive = false
    }
  }, [cached, current, source])

  return here ?? cached ?? latest
}
