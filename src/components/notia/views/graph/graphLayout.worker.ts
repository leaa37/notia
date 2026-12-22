import { layoutGraph, type LayoutRequest } from './graphLayout'

/** Runs the graph's first layout off the main thread. */
self.onmessage = (event: MessageEvent<LayoutRequest & { id: number }>) => {
  const { id, ...request } = event.data
  try {
    self.postMessage({ id, positions: layoutGraph(request) })
  } catch {
    self.postMessage({ id, positions: null })
  }
}
