import { backendSupports, callBackend } from '../transport'
import type { PreparedSvg, SvgKind } from '../../engines/markdown/svgBlocks'

/*
 * The figure of an SVG block, as Rust prepares it (`markdown_svg_prepare`):
 * it checks and cleans the SVG, takes the SMIL out of a static block and
 * writes the controls of an animated one. The same text
 * asks once: the editor draws the preview again on every change.
 */

const CACHE_LIMIT = 64
const cache = new Map<string, Promise<PreparedSvg>>()

export function prepareSvgBlock(source: string, kind: SvgKind): Promise<PreparedSvg> {
  if (!backendSupports('markdown_svg_prepare')) {
    return Promise.reject(new Error('La vista del SVG no está disponible acá.'))
  }
  const key = `${kind}\n${source}`
  const cached = cache.get(key)
  if (cached) return cached
  const request = callBackend<PreparedSvg>('markdown_svg_prepare', { payload: { source, kind } })
  cache.set(key, request)
  // A refused SVG is asked again once the text changes; a failed call, now.
  request.catch(() => cache.delete(key))
  if (cache.size > CACHE_LIMIT) {
    const oldest = cache.keys().next().value
    if (oldest !== undefined) cache.delete(oldest)
  }
  return request
}
