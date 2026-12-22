import { useEffect, useId, useState } from 'react'
import { readWikiMetrics, setReaderNote, type WikiMetrics, type WikiMetricsCount, type WikiMetricsReader } from '../services/publicSpaceClient'
import { NoteDialog } from './OwnerDialogs'

/** The search asks the server once typing pauses. */
const SEARCH_DELAY_MS = 300

const COUNTRY_NAMES = (() => {
  try {
    return new Intl.DisplayNames(['es'], { type: 'region' })
  } catch {
    return null
  }
})()

const DATE_FORMAT = new Intl.DateTimeFormat('es', { dateStyle: 'short', timeStyle: 'short' })

function countryName(code: string | null): string {
  if (!code) return 'Sin datos'
  try {
    return COUNTRY_NAMES?.of(code) ?? code
  } catch {
    return code
  }
}

function placeOf(reader: WikiMetricsReader): string {
  return reader.region ? `${countryName(reader.country)} · ${reader.region}` : countryName(reader.country)
}

function deviceOf(reader: WikiMetricsReader): string {
  const parts = [reader.device, reader.system, reader.browser].filter(Boolean)
  return parts.length > 0 ? parts.join(' · ') : 'Sin datos'
}

interface Loaded {
  metrics: WikiMetrics | null
  error: string | null
}

function CountTable({ title, rows }: { title: string; rows: WikiMetricsCount[] }) {
  const titleId = useId()
  return (
    <div className="ps-metrics-table-wrap">
      <table className="ps-metrics-table" aria-labelledby={titleId}>
        <thead>
          <tr><th scope="col" id={titleId}>{title}</th><th scope="col">Lectores</th><th scope="col">Visitas</th></tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.label}><td>{row.label}</td><td>{row.visitors}</td><td>{row.visits}</td></tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}

/** The wiki's readers, for its Owner, in a page of its own: what the server
 * counted, a search by tag or note, and a note for each reader. */
export function MetricsPage() {
  const [loaded, setLoaded] = useState<Loaded>({ metrics: null, error: null })
  const [busy, setBusy] = useState(true)
  const [query, setQuery] = useState('')
  const [version, setVersion] = useState(0)
  const [noting, setNoting] = useState<WikiMetricsReader | null>(null)
  const searchId = useId()

  useEffect(() => {
    const controller = new AbortController()
    setBusy(true)
    const timer = window.setTimeout(() => {
      readWikiMetrics(query.trim(), controller.signal)
        .then((metrics) => setLoaded({ metrics, error: null }))
        .catch((error: unknown) => {
          if (!controller.signal.aborted) setLoaded((current) => ({ ...current, error: error instanceof Error ? error.message : 'No se pudieron leer las métricas.' }))
        })
        .finally(() => { if (!controller.signal.aborted) setBusy(false) })
    }, version === 0 && !query ? 0 : SEARCH_DELAY_MS)
    return () => {
      window.clearTimeout(timer)
      controller.abort()
    }
  }, [query, version])

  const { metrics, error } = loaded
  const refresh = () => setVersion((current) => current + 1)

  const saveNote = async (reader: WikiMetricsReader, note: string) => {
    await setReaderNote(reader.id, note)
    setNoting(null)
    refresh()
  }

  return (
    <div className="ps-metrics-page" aria-busy={busy}>
      <div className="ps-metrics-top">
        <h1 className="ps-metrics-title">Métricas de lectores</h1>
        <button type="button" className="ps-button" onClick={refresh} disabled={busy}>{busy ? 'Actualizando…' : 'Actualizar'}</button>
      </div>
      <p className="ps-metrics-intro">
        Cada navegador que abre la wiki cuenta como un lector, con un código propio; esta computadora no cuenta. El lugar sale de la zona horaria del navegador y el dispositivo, de lo que el navegador dice de sí mismo, así que los dos son aproximados.
      </p>
      {error ? <p className="ps-dialog-error" role="alert">{error}</p> : null}
      {!metrics ? (
        error ? null : <div className="ps-loading" role="status" aria-label="Cargando las métricas"><span /><span /><span /></div>
      ) : (
        <div className="ps-metrics">
          <dl className="ps-metrics-tiles">
            <div className="ps-metrics-tile"><dt>Lectores únicos</dt><dd>{metrics.visitors}</dd></div>
            <div className="ps-metrics-tile"><dt>Visitas</dt><dd>{metrics.visits}</dd></div>
            <div className="ps-metrics-tile"><dt>Páginas publicadas</dt><dd>{metrics.pageCount}</dd></div>
            <div className="ps-metrics-tile"><dt>Leído en promedio</dt><dd>{metrics.averageCoverage} %</dd></div>
          </dl>
          {metrics.visitors === 0 ? (
            <p className="ps-metrics-intro">Todavía nadie abrió la wiki desde otro dispositivo.</p>
          ) : (
            <>
              <section className="ps-metrics-section" aria-labelledby="ps-metrics-places">
                <h2 id="ps-metrics-places" className="ps-metrics-heading">Lugar de origen</h2>
                <div className="ps-metrics-table-wrap">
                  <table className="ps-metrics-table" aria-labelledby="ps-metrics-places">
                    <thead>
                      <tr><th scope="col">País</th><th scope="col">Provincia o región</th><th scope="col">Lectores</th><th scope="col">Visitas</th></tr>
                    </thead>
                    <tbody>
                      {metrics.places.map((entry) => (
                        <tr key={`${entry.country ?? ''}|${entry.region ?? ''}`}>
                          <td>{countryName(entry.country)}</td>
                          <td>{entry.region ?? '—'}</td>
                          <td>{entry.visitors}</td>
                          <td>{entry.visits}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </section>
              <section className="ps-metrics-section" aria-labelledby="ps-metrics-devices">
                <h2 id="ps-metrics-devices" className="ps-metrics-heading">Dispositivos</h2>
                <div className="ps-metrics-devices">
                  <CountTable title="Tipo" rows={metrics.devices.kinds} />
                  <CountTable title="Sistema" rows={metrics.devices.systems} />
                  <CountTable title="Navegador" rows={metrics.devices.browsers} />
                </div>
              </section>
              <section className="ps-metrics-section" aria-labelledby="ps-metrics-readers">
                <h2 id="ps-metrics-readers" className="ps-metrics-heading">Lectores</h2>
                <label className="ps-field ps-metrics-search" htmlFor={searchId}>
                  <span>Buscar por código o nota</span>
                  <input id={searchId} type="search" value={query} placeholder="a1b2c3d4" autoComplete="off" spellCheck={false} onChange={(event) => setQuery(event.target.value)} />
                </label>
                {metrics.readers.length === 0 ? (
                  <p className="ps-metrics-intro" role="status">Ningún lector coincide con «{query.trim()}».</p>
                ) : (
                  <>
                    <div className="ps-metrics-table-wrap">
                      <table className="ps-metrics-table" aria-labelledby="ps-metrics-readers">
                        <thead>
                          <tr>
                            <th scope="col">Lector</th><th scope="col">Nota</th><th scope="col">Lugar</th><th scope="col">Dispositivo</th>
                            <th scope="col">Visitas</th><th scope="col">Última visita</th><th scope="col">Páginas visitadas</th>
                          </tr>
                        </thead>
                        <tbody>
                          {metrics.readers.map((reader) => (
                            <tr key={reader.id}>
                              <td><code>{reader.tag}</code></td>
                              <td className="ps-metrics-note">
                                {reader.note ? <span>{reader.note}</span> : null}
                                <button type="button" className="ps-button ps-metrics-note-button" aria-label={`${reader.note ? 'Editar la nota' : 'Agregar una nota'} del lector ${reader.tag}`} onClick={() => setNoting(reader)}>
                                  {reader.note ? 'Editar' : 'Agregar nota'}
                                </button>
                              </td>
                              <td>{placeOf(reader)}</td>
                              <td>{deviceOf(reader)}</td>
                              <td>{reader.visits}</td>
                              <td>{DATE_FORMAT.format(reader.lastSeen)}</td>
                              <td>
                                <div className="ps-metrics-coverage">
                                  <span className="ps-metrics-bar" aria-hidden="true"><span style={{ width: `${reader.coverage}%` }} /></span>
                                  <span>{reader.coverage} % <small>({reader.pagesRead} de {metrics.pageCount})</small></span>
                                </div>
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                    {metrics.matching > metrics.readers.length ? (
                      <p className="ps-metrics-intro">Se muestran los {metrics.readers.length} que leyeron más recientemente de {metrics.matching}. Buscá por código o nota para encontrar otro.</p>
                    ) : null}
                  </>
                )}
              </section>
            </>
          )}
        </div>
      )}
      {noting ? <NoteDialog tag={noting.tag} initialNote={noting.note ?? ''} onSubmit={(note) => saveNote(noting, note)} onClose={() => setNoting(null)} /> : null}
    </div>
  )
}
