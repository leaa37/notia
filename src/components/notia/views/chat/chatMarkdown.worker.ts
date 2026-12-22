import { parseMarkdownBlocks } from './chatMarkdownBlocks'

/** Parses long chat Markdown off the main thread. */
self.onmessage = (event: MessageEvent<{ id: number; source: string }>) => {
  const { id, source } = event.data
  try {
    self.postMessage({ id, blocks: parseMarkdownBlocks(source) })
  } catch {
    self.postMessage({ id, blocks: null })
  }
}
