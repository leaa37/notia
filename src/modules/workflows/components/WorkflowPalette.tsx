import { useMemo, useState, type DragEvent } from 'react'
import { Bot, FileCode2, Image as ImageIcon, Plus, RefreshCw, Search } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import type { NodeKind, Palette } from '../types/workflowsTypes'

/** Lo que se arrastra de la paleta al lienzo. */
export const PALETTE_DRAG_TYPE = 'application/x-notia-workflow-node'

export interface PaletteItem {
  kind: NodeKind
  script?: string
}

interface WorkflowPaletteProps {
  palette: Palette | null
  loading: boolean
  onAdd: (item: PaletteItem) => void
  onRefresh: () => void
}

function dragStart(event: DragEvent<HTMLElement>, item: PaletteItem) {
  event.dataTransfer.setData(PALETTE_DRAG_TYPE, JSON.stringify(item))
  event.dataTransfer.effectAllowed = 'copy'
}

/**
 * Los nodos que se pueden agregar: IA e Imagen arriba, después los scripts.
 * Con mouse se arrastran al lienzo; con el dedo se toca «Agregar» y el nodo
 * aparece en el centro visible.
 */
export function WorkflowPalette({ palette, loading, onAdd, onRefresh }: WorkflowPaletteProps) {
  const [query, setQuery] = useState('')
  const scripts = useMemo(() => {
    const needle = query.trim().toLowerCase()
    return (palette?.scripts ?? []).filter((script) => !needle || script.name.includes(needle) || script.description.toLowerCase().includes(needle))
  }, [palette, query])

  return (
    <nav className="wf-palette" aria-label="Nodos para agregar">
      <header className="wf-palette__header">
        <h2>Nodos</h2>
        <NotiaButton type="button" variant="ghost" size="icon" aria-label="Actualizar la lista de scripts" onClick={onRefresh} disabled={loading}>
          <RefreshCw size={15} />
        </NotiaButton>
      </header>
      <label className="wf-palette__search">
        <Search size={14} aria-hidden="true" />
        <input type="search" aria-label="Buscar un script" placeholder="Buscar un script" value={query} onChange={(event) => setQuery(event.target.value)} />
      </label>
      <ul className="wf-palette__list">
        <li className="wf-palette__item" data-kind="ai" draggable onDragStart={(event) => dragStart(event, { kind: 'ai' })}>
          <Bot size={16} aria-hidden="true" />
          <div>
            <strong>IA</strong>
            <p>Un turno del asistente con su propio prompt: clasifica, resume, decide o elige una rama.</p>
          </div>
          <NotiaButton type="button" variant="secondary" size="sm" onClick={() => onAdd({ kind: 'ai' })} aria-label="Agregar un nodo IA"><Plus size={14} /> Agregar</NotiaButton>
        </li>
        <li className="wf-palette__item" data-kind="image" draggable onDragStart={(event) => dragStart(event, { kind: 'image' })}>
          <ImageIcon size={16} aria-hidden="true" />
          <div>
            <strong>Imagen</strong>
            <p>Genera o edita una imagen con el modelo de imágenes.</p>
            {palette && !palette.image.available ? <p className="wf-warning">{palette.image.reason}</p> : null}
          </div>
          <NotiaButton type="button" variant="secondary" size="sm" onClick={() => onAdd({ kind: 'image' })} aria-label="Agregar un nodo Imagen"><Plus size={14} /> Agregar</NotiaButton>
        </li>
        {loading && !palette ? <li className="wf-muted" role="status">Cargando los scripts…</li> : null}
        {palette && palette.scripts.length === 0 ? <li className="wf-muted">No hay scripts en .agent/scripts todavía: pedile a la IA que escriba los que falten.</li> : null}
        {scripts.map((script) => (
          <li key={script.name} className="wf-palette__item" data-kind="script" draggable onDragStart={(event) => dragStart(event, { kind: 'script', script: script.name })}>
            <FileCode2 size={16} aria-hidden="true" />
            <div>
              <strong>{script.name}</strong>
              {script.description ? <p>{script.description}</p> : null}
              <p className="wf-palette__ports">
                {script.inputs.length > 0 ? `Entradas: ${script.inputs.map((port) => port.name).join(', ')}` : 'Sin entradas'}
                {' · '}
                {`Salidas: ${script.outputs.map((port) => port.name).join(', ')}`}
              </p>
            </div>
            <NotiaButton type="button" variant="secondary" size="sm" onClick={() => onAdd({ kind: 'script', script: script.name })} aria-label={`Agregar el script ${script.name}`}><Plus size={14} /> Agregar</NotiaButton>
          </li>
        ))}
      </ul>
    </nav>
  )
}
