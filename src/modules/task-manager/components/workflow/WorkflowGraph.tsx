import { useEffect, useRef } from 'react'
import { selectTheme } from '../../../../features/preferences/preferencesSelectors'
import { useAppSelector } from '../../../../store/hooks'
import { useMermaidRender } from '../../../mermaid/hooks/useMermaidRender'

/** Nodes closer than the default: the flow grows downward. */
const COMPACT_FLOWCHART = JSON.stringify({
  fontFamily: "'Public Sans', 'Segoe UI', system-ui, sans-serif",
  flowchart: { nodeSpacing: 24, rankSpacing: 28, padding: 8 },
})
/** Mermaid names each node after the id Rust gave it: «…flowchart-n3-12». */
const GRAPH_NODE_ID = /(?:^|-)flowchart-(n\d+)-\d+$/

interface WorkflowGraphProps {
  /** Mermaid source written by Rust; the state of each node comes as its class. */
  code: string
  label: string
  /** Touching a node; the same is offered by the controls around the diagram. */
  onPickNode?: (graphId: string) => void
}

/** The diagram of a workflow, colored by the state of each step. */
export function WorkflowGraph({ code, label, onPickNode }: WorkflowGraphProps) {
  const appTheme = useAppSelector(selectTheme)
  const { result, error } = useMermaidRender({ code, config: COMPACT_FLOWCHART, theme: appTheme === 'light' ? 'light' : 'dark' })
  const boxRef = useRef<HTMLDivElement | null>(null)
  const svg = result?.svg ?? ''

  // The step the task is on starts in view.
  useEffect(() => {
    const box = boxRef.current
    const current = box?.querySelector<SVGGElement>('g.node.current')
    if (!box || !current) return
    const boxBounds = box.getBoundingClientRect()
    const bounds = current.getBoundingClientRect()
    box.scrollTop += bounds.top - boxBounds.top - (boxBounds.height - bounds.height) / 2
    box.scrollLeft += bounds.left - boxBounds.left - (boxBounds.width - bounds.width) / 2
  }, [svg])

  if (error) return <pre className="twf-graph-fallback" aria-label={label}>{code}</pre>
  if (!svg) return <div className="twf-graph is-loading" role="status">Dibujando el flujo…</div>
  return (
    <div
      ref={boxRef}
      className={`twf-graph${onPickNode ? ' is-clickable' : ''}`}
      role="img"
      aria-label={label}
      onClick={(event) => {
        const node = event.target instanceof Element ? event.target.closest('g.node') : null
        const graphId = node ? GRAPH_NODE_ID.exec(node.id)?.[1] : undefined
        if (graphId) onPickNode?.(graphId)
      }}
      // The SVG comes from Mermaid's renderer over a diagram Rust wrote.
      dangerouslySetInnerHTML={{ __html: svg }}
    />
  )
}
