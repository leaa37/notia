/**
 * Qué mira la persona en Tareas IA, para el chat lateral: la tarea abierta y
 * la parte del flujo que tocó. Es estado de presentación compartido entre la
 * vista y el panel derecho; Rust valida el nodo y arma el contexto del chat.
 */
export interface AiTaskChatFocus {
  libraryId: string
  taskId: string
  taskTitle: string
  /** Id del nodo del flujo (`plan`, `s2`, `r1`…); `null` para toda la tarea. */
  node: string | null
  /** Cómo lo nombra Rust: «Paso 2 · Leer el índice». */
  nodeLabel: string
}

let current: AiTaskChatFocus | null = null
const listeners = new Set<() => void>()

export function getAiTaskChatFocus(): AiTaskChatFocus | null {
  return current
}

export function subscribeAiTaskChatFocus(listener: () => void): () => void {
  listeners.add(listener)
  return () => { listeners.delete(listener) }
}

function sameFocus(a: AiTaskChatFocus | null, b: AiTaskChatFocus | null): boolean {
  if (a === null || b === null) return a === b
  return a.libraryId === b.libraryId && a.taskId === b.taskId && a.taskTitle === b.taskTitle && a.node === b.node && a.nodeLabel === b.nodeLabel
}

export function setAiTaskChatFocus(next: AiTaskChatFocus | null): void {
  if (sameFocus(current, next)) return
  current = next
  listeners.forEach((listener) => listener())
}
