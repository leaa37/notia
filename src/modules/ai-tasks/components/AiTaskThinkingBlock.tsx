import { useLayoutEffect, useRef } from 'react'
import { Brain } from 'lucide-react'
import { ChatMarkdownMessage } from '../../../components/notia/views/chat/ChatMarkdownMessage'
import type { NotiaLibrary } from '../../../types/notia'
import { useAiTaskThinking } from '../hooks/useAiTaskThinking'
import type { AiTaskDetail, AiTaskThinking } from '../types/aiTasksTypes'

/** Distance from the end that still counts as «reading the end». */
const FOLLOW_THRESHOLD_PX = 24

/**
 * El thinking de la fase en curso. Sigue el final del texto mientras llega
 * solo si la persona está leyendo el final: si subió para leer, no la mueve.
 */
export function AiTaskThinkingBlock({ thinking }: { thinking: AiTaskThinking }) {
  const contentRef = useRef<HTMLDivElement | null>(null)
  const followRef = useRef(true)

  useLayoutEffect(() => {
    followRef.current = true
  }, [thinking.requestId])

  useLayoutEffect(() => {
    const container = contentRef.current
    if (container && followRef.current) container.scrollTop = container.scrollHeight
  }, [thinking.text])

  const handleScroll = () => {
    const container = contentRef.current
    if (!container) return
    followRef.current = container.scrollHeight - container.scrollTop - container.clientHeight <= FOLLOW_THRESHOLD_PX
  }

  return (
    <section className="ait-section ait-thinking" data-phase={thinking.phase} aria-labelledby="ait-thinking-title">
      <h3 id="ait-thinking-title"><Brain size={14} aria-hidden="true" /> {thinking.label}</h3>
      {thinking.text.trim() ? (
        <div ref={contentRef} className="ait-thinking__content" tabIndex={0} onScroll={handleScroll}>
          <ChatMarkdownMessage source={thinking.text} />
        </div>
      ) : (
        <div className="ait-thinking__dots" role="status" aria-label="Pensando">
          <span />
          <span />
          <span />
        </div>
      )}
    </section>
  )
}

/**
 * El thinking en vivo de la tarea. Guarda su propio estado para que cada
 * fragmento redibuje solo este bloque y no el panel ni la lista.
 */
export function AiTaskLiveThinking({ library, task }: { library: NotiaLibrary; task: AiTaskDetail }) {
  const thinking = useAiTaskThinking(library, task)
  return thinking ? <AiTaskThinkingBlock thinking={thinking} /> : null
}
