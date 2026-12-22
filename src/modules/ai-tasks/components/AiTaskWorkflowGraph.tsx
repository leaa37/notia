import { useEffect, useRef, type MouseEvent } from 'react'
import { useAppSelector } from '../../../store/hooks'
import { selectTheme } from '../../../features/preferences/preferencesSelectors'
import { useMermaidRender } from '../../mermaid/hooks/useMermaidRender'

/** Nodos más juntos que el diagrama por defecto: el flujo crece hacia abajo. */
const COMPACT_FLOWCHART = JSON.stringify({ flowchart: { nodeSpacing: 24, rankSpacing: 28, padding: 8 } })

/** Mermaid names each node `flowchart-<id>-<n>` (with the diagram's prefix). */
const NODE_ID = /flowchart-([A-Za-z0-9_]+)-\d+$/

function nodeIdOf(element: Element): string | null {
  return element.getAttribute('data-id') ?? NODE_ID.exec(element.id)?.[1] ?? null
}

interface AiTaskWorkflowGraphProps {
  code: string
  /** El nodo del que habla el chat lateral, resaltado en el diagrama. */
  focusedNode?: string | null
  /** Tocar un nodo lo elige para el chat lateral. */
  onSelectNode?: (node: string) => void
}

/**
 * El flujo de la tarea: el diagrama Mermaid que arma Rust, con el tema de la
 * app. Cada nodo trae la clase de su estado y la hoja de estilos lo colorea
 * con los tokens del tema. Tocar un nodo lo elige para el chat lateral.
 */
export function AiTaskWorkflowGraph({ code, focusedNode = null, onSelectNode }: AiTaskWorkflowGraphProps) {
  const appTheme = useAppSelector(selectTheme)
  const { result, error } = useMermaidRender({ code, config: COMPACT_FLOWCHART, theme: appTheme })
  const containerRef = useRef<HTMLDivElement | null>(null)
  const svg = result?.svg ?? null

  useEffect(() => {
    const container = containerRef.current
    if (!container) return
    container.querySelectorAll('g.node').forEach((node) => {
      node.classList.toggle('is-focused', focusedNode !== null && nodeIdOf(node) === focusedNode)
    })
  }, [svg, focusedNode])

  if (error) {
    return <pre className="ait-graph__fallback" aria-label="Flujo de la tarea">{code}</pre>
  }
  if (!svg) {
    return <div className="ait-graph ait-graph--loading" role="status">Dibujando el flujo…</div>
  }

  const handleClick = (event: MouseEvent<HTMLDivElement>) => {
    const node = (event.target as Element).closest('g.node')
    const id = node ? nodeIdOf(node) : null
    if (id) onSelectNode?.(id)
  }

  return (
    <div
      ref={containerRef}
      className="ait-graph"
      data-selectable={Boolean(onSelectNode)}
      role="img"
      aria-label="Flujo de la tarea: plan, pasos y revisiones"
      onClick={handleClick}
      // The SVG comes from Mermaid's renderer over a diagram Rust wrote.
      dangerouslySetInnerHTML={{ __html: svg }}
    />
  )
}
