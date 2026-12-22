/**
 * Pedidos de abrir un workflow en su editor, desde fuera del panel (el
 * enlace «Abrir workflow» de una respuesta del chat). Estado de
 * presentación: la pestaña Workflows lo toma al montarse.
 */
let requested: string | null = null
const listeners = new Set<(name: string) => void>()

/** El esquema de los enlaces que pone Rust: `notia-workflow:<nombre>`. */
export const WORKFLOW_LINK_PREFIX = 'notia-workflow:'

export function workflowFromHref(href: string): string | null {
  const trimmed = href.trim()
  if (!trimmed.startsWith(WORKFLOW_LINK_PREFIX)) return null
  const name = trimmed.slice(WORKFLOW_LINK_PREFIX.length)
  return name ? name : null
}

export function requestOpenWorkflow(name: string): void {
  requested = name
  listeners.forEach((listener) => listener(name))
}

/** El workflow pedido, una sola vez. */
export function takeRequestedWorkflow(): string | null {
  const name = requested
  requested = null
  return name
}

export function subscribeOpenWorkflow(listener: (name: string) => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}
