import { useEffect, useState } from 'react'
import type { LayoutPositions, LayoutRequest } from './graphLayout'

/** Longest wait for the worker before the view lays the graph out itself. */
const LAYOUT_TIMEOUT_MS = 4000
/** Steps of the first layout, in the worker. */
export const WORKER_LAYOUT_TICKS = 160

let worker: Worker | null = null
let nextId = 1

function layoutWorker(): Worker | null {
  if (typeof Worker === 'undefined') return null
  try {
    worker ??= new Worker(new URL('./graphLayout.worker.ts', import.meta.url), { type: 'module' })
    return worker
  } catch {
    return null
  }
}

/**
 * The first positions of the graph, computed in a Web Worker. `undefined`
 * while it computes; `null` when there is no worker (tests, an old
 * WebView) or it took too long: the view then lays it out as before.
 */
export function useGraphLayout(request: LayoutRequest | null): LayoutPositions | null | undefined {
  const [result, setResult] = useState<{ request: LayoutRequest; positions: LayoutPositions | null } | null>(null)

  useEffect(() => {
    if (!request) return
    const current = layoutWorker()
    if (!current) {
      setResult({ request, positions: null })
      return
    }
    const id = nextId++
    let settled = false
    const finish = (positions: LayoutPositions | null) => {
      if (settled) return
      settled = true
      current.removeEventListener('message', onMessage)
      window.clearTimeout(timer)
      setResult({ request, positions })
    }
    const onMessage = (event: MessageEvent<{ id: number; positions: LayoutPositions | null }>) => {
      if (event.data.id === id) finish(event.data.positions)
    }
    const timer = window.setTimeout(() => finish(null), LAYOUT_TIMEOUT_MS)
    current.addEventListener('message', onMessage)
    current.postMessage({ ...request, id })
    return () => {
      settled = true
      current.removeEventListener('message', onMessage)
      window.clearTimeout(timer)
    }
  }, [request])

  if (!request) return null
  return result && result.request === request ? result.positions : undefined
}
