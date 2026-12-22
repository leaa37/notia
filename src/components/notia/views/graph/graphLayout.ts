import { forceCenter, forceLink, forceManyBody, forceSimulation, type SimulationLinkDatum, type SimulationNodeDatum } from 'd3-force'

/** What the layout needs of the graph: each note, its folder and its links. */
export interface LayoutRequest {
  nodes: { path: string; folder: string }[]
  links: { source: string; target: string }[]
  repulsion: number
  linkDistance: number
  cohesion: number
  aspect: number
  spread: number
  ticks: number
}

/** Positions by path. */
export type LayoutPositions = Record<string, [number, number]>

interface LayoutNode extends SimulationNodeDatum {
  path: string
  folder: string
}

/**
 * The first positions of the graph: the same forces the view uses (charge,
 * links, center and the pull of each folder toward its own place), run
 * `ticks` times without drawing. It runs in a Web Worker
 * (`graphLayout.worker.ts`), so a large library never freezes the window
 * while the graph opens; the view starts from these positions and only
 * refines them.
 */
export function layoutGraph(request: LayoutRequest): LayoutPositions {
  const nodes: LayoutNode[] = request.nodes.map((node) => ({ path: node.path, folder: node.folder }))
  const links: SimulationLinkDatum<LayoutNode>[] = request.links.map((link) => ({ source: link.source, target: link.target }))
  const sizes = new Map<string, number>()
  for (const node of nodes) {
    if (node.folder) sizes.set(node.folder, (sizes.get(node.folder) ?? 0) + 1)
  }
  const folders = [...sizes.keys()].sort((left, right) => (sizes.get(right) ?? 0) - (sizes.get(left) ?? 0))
  const radius = folders.length > 1 ? (60 + 28 * Math.sqrt(nodes.length)) * request.spread : 0
  const stretch = Math.sqrt(request.aspect)
  const anchors = new Map(folders.map((folder, index) => {
    const angle = -Math.PI / 2 + (index * 2 * Math.PI) / folders.length
    return [folder, { x: (Math.cos(angle) * radius) / stretch, y: Math.sin(angle) * radius * stretch }]
  }))
  const strength = request.cohesion / 100
  const folderForce = (alpha: number) => {
    for (const node of nodes) {
      const anchor = anchors.get(node.folder) ?? { x: 0, y: 0 }
      node.vx = (node.vx ?? 0) + (anchor.x - (node.x ?? 0)) * strength * alpha
      node.vy = (node.vy ?? 0) + (anchor.y - (node.y ?? 0)) * strength * alpha
    }
  }
  const simulation = forceSimulation(nodes)
    .force('link', forceLink<LayoutNode, SimulationLinkDatum<LayoutNode>>(links).id((node) => node.path).distance(request.linkDistance))
    .force('charge', forceManyBody().strength(-request.repulsion))
    .force('center', forceCenter(0, 0))
    .force('folder', folderForce)
    .alphaDecay(0.06)
    .velocityDecay(0.4)
    .stop()
  for (let tick = 0; tick < request.ticks; tick += 1) simulation.tick()
  const positions: LayoutPositions = {}
  for (const node of nodes) positions[node.path] = [node.x ?? 0, node.y ?? 0]
  return positions
}
