import { useCallback, useEffect, useRef, useState } from 'react'
import type { NotiaLibrary } from '../../../types/notia'
import { aiTasksErrorMessage, getAiTask, listAiTasks, subscribeToAiTasks } from '../services/aiTasksService'
import type { AiTaskCard, AiTaskDetail } from '../types/aiTasksTypes'

export type AiTasksLoadStatus = 'loading' | 'ready' | 'error'

/** Las horas «Hoy · 15:00» las escribe Rust: el panel se recarga cada minuto. */
const REFRESH_INTERVAL_MS = 60_000

/**
 * Estado de presentación del panel: la lista de tareas y el detalle de la
 * elegida, que Rust arma; se recargan con cada evento del core, cada minuto
 * y al recuperar el foco.
 */
export function useAiTasks(library: NotiaLibrary, selectedId: string | null) {
  const [tasks, setTasks] = useState<AiTaskCard[]>([])
  const [detail, setDetail] = useState<AiTaskDetail | null>(null)
  const [status, setStatus] = useState<AiTasksLoadStatus>('loading')
  const [loadError, setLoadError] = useState<string | null>(null)
  // One load at a time: a change that arrives meanwhile queues one more pass,
  // so a busy task never starves the panel. A load started before the library
  // or the selection changed is discarded.
  const paramsRef = useRef({ library, selectedId })
  const generationRef = useRef(0)
  const loadingRef = useRef(false)
  const queuedRef = useRef(false)

  const reload = useCallback(async () => {
    if (loadingRef.current) {
      queuedRef.current = true
      return
    }
    loadingRef.current = true
    try {
      do {
        queuedRef.current = false
        const generation = generationRef.current
        const { library: current, selectedId: currentId } = paramsRef.current
        try {
          const [nextTasks, nextDetail] = await Promise.all([
            listAiTasks(current),
            currentId ? getAiTask(current, currentId).catch(() => null) : Promise.resolve(null),
          ])
          if (generation !== generationRef.current) continue
          setTasks(nextTasks)
          setDetail(nextDetail)
          setLoadError(null)
          setStatus('ready')
        } catch (reason) {
          if (generation !== generationRef.current) continue
          setLoadError(aiTasksErrorMessage(reason))
          setStatus('error')
        }
      } while (queuedRef.current)
    } finally {
      loadingRef.current = false
    }
  }, [])

  useEffect(() => {
    paramsRef.current = { library, selectedId }
    generationRef.current += 1
    void reload()
  }, [library, selectedId, reload])

  useEffect(() => {
    let disposed = false
    let unlisten: (() => void) | null = null
    void subscribeToAiTasks(library, () => { void reload() }).then((stop) => {
      if (disposed) stop()
      else unlisten = stop
    })
    const handleFocus = () => { void reload() }
    window.addEventListener('focus', handleFocus)
    const timer = window.setInterval(() => { void reload() }, REFRESH_INTERVAL_MS)
    return () => {
      disposed = true
      unlisten?.()
      window.removeEventListener('focus', handleFocus)
      window.clearInterval(timer)
    }
  }, [library, reload])

  return { tasks, detail, status, loadError, reload }
}
