/**
 * El workflow abierto en el editor, para el chat lateral de «Pedirle a la
 * IA». Es estado de presentación compartido entre el editor y el panel
 * derecho; Rust lee el workflow y arma el contexto del chat.
 */
export interface WorkflowChatFocus {
  libraryId: string
  name: string
  /** Sube cada vez que la IA guarda un cambio, para que el editor se recargue. */
  reloads: number
}

let current: WorkflowChatFocus | null = null
const listeners = new Set<() => void>()

export function getWorkflowChatFocus(): WorkflowChatFocus | null {
  return current
}

export function subscribeWorkflowChatFocus(listener: () => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

export function setWorkflowChatFocus(next: { libraryId: string; name: string } | null): void {
  if (next === null ? current === null : current?.libraryId === next.libraryId && current.name === next.name) return
  current = next ? { ...next, reloads: 0 } : null
  listeners.forEach((listener) => listener())
}

/** La IA cambió datos en un turno sobre el workflow abierto. */
export function notifyWorkflowChanged(): void {
  if (!current) return
  current = { ...current, reloads: current.reloads + 1 }
  listeners.forEach((listener) => listener())
}
