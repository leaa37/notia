import { useCallback, useEffect, useState } from 'react'
import { Maximize2, X } from 'lucide-react'
import type { NotiaLibrary } from '../../../types/notia'
import { getFinanceMetrics } from '../services/financeService'
import { useFinanceResource } from '../hooks/useFinanceResource'
import { formatAmount } from '../engines/financeFormat'
import type { ExpenseKind, FinanceMetrics, MetricsMonth } from '../types/financeScreen'
import { FinanceCard, FinanceStatus } from './FinanceParts'

/**
 * «Métricas»: what was paid each month by kind (cards, loans, services,
 * card taxes, other expenses) and what comes in the next ones. Every figure
 * and estimate comes from Rust; this only draws it.
 */
export function FinanceMetricsTab({ library }: { library: NotiaLibrary }) {
  const load = useCallback(() => getFinanceMetrics(library), [library])
  const { data, error, isLoading, reload } = useFinanceResource(load, 'No se pudieron leer las métricas.')
  const [chosen, setChosen] = useState<string | null>(null)
  const [landscape, setLandscape] = useState(false)
  if (!data) return <FinanceStatus isLoading={isLoading} error={error} onRetry={reload} />
  const selected = data.months.find((month) => month.month === (chosen ?? data.currentMonth)) ?? data.months[0]
  return <div className="finance-metrics">
    {error && <FinanceStatus isLoading={false} error={error} onRetry={reload} />}
    <div className="finance-split finance-card finance-metrics__summary">
      <div><span className="finance-mono-label">Pagás por mes</span><strong className="finance-figure">{formatAmount(data.average, 'ARS', 0)}</strong><span className="finance-card__sub">promedio de los últimos meses</span></div>
      <div><span className="finance-mono-label">El mes que viene</span><strong className="finance-figure">{data.nextEstimated ? '≈ ' : ''}{formatAmount(data.next, 'ARS', 0)}</strong><span className="finance-card__sub">{data.nextEstimated ? 'con estimaciones' : 'cuotas que vencen'}</span></div>
    </div>
    <FinanceCard
      title="Cómo venís pagando"
      sub="En pesos, por mes. Tocá un mes para ver el detalle."
      action={<button type="button" className="finance-button finance-button--ghost finance-button--small" onClick={() => setLandscape(true)}><Maximize2 size={14} aria-hidden="true" />Ver en horizontal</button>}
    >
      <MetricsChart metrics={data} selected={selected.month} onSelect={setChosen} />
      <MetricsLegend metrics={data} />
    </FinanceCard>
    <MonthDetail month={selected} metrics={data} />
    <FinanceCard title="Por tipo de gasto" sub="Lo que pagás por mes y lo que viene el mes que viene.">
      <ul className="finance-pay-list finance-metrics__kinds" role="list">
        {data.kinds.map((kind) => <li key={kind.key} className="finance-pay-row">
          <span className="finance-pay-row__main">
            <span className="finance-pay-row__name"><i className={`finance-swatch finance-series--${kind.key}`} aria-hidden="true" /> {kind.label}</span>
            <span className="finance-pay-row__sub">Por mes: {formatAmount(kind.average, 'ARS', 0)}</span>
          </span>
          <span className="finance-pay-row__amount">{kind.nextEstimated ? '≈ ' : ''}{formatAmount(kind.next, 'ARS', 0)}</span>
        </li>)}
      </ul>
      <ul className="finance-metrics__notes">{data.notes.map((note) => <li key={note}>{note}</li>)}</ul>
    </FinanceCard>
    {landscape && <LandscapeChart metrics={data} selected={selected.month} onSelect={setChosen} onClose={() => setLandscape(false)} />}
  </div>
}

function amount(value: string): number {
  return Number(value) || 0
}

/** One bar per month: what was paid, solid; what is to pay, lighter; an estimate, striped. */
function MetricsChart({ metrics, selected, onSelect }: { metrics: FinanceMetrics; selected: string; onSelect: (month: string) => void }) {
  const max = Math.max(1, ...metrics.months.map((month) => amount(month.total)))
  return <div className="finance-metrics-chart" style={{ gridTemplateColumns: `repeat(${metrics.months.length}, minmax(0, 1fr))` }}>
    {metrics.months.map((month) => <button
      key={month.month}
      type="button"
      className={`finance-metrics-chart__month${month.current ? ' is-current' : ''}${month.projected ? ' is-projected' : ''}${month.month === selected ? ' is-selected' : ''}`}
      aria-pressed={month.month === selected}
      aria-label={`${month.longLabel}: ${formatAmount(month.total, 'ARS', 0)}${month.projected ? ', proyección' : ''}`}
      onClick={() => onSelect(month.month)}
    >
      <span className="finance-metrics-chart__total">{amount(month.total) > 0 ? shortAmount(amount(month.total)) : ''}</span>
      <span className="finance-metrics-chart__bar">
        <span className="finance-metrics-chart__stack" style={{ height: `${(amount(month.total) * 100) / max}%` }}>
          {month.values.flatMap((value) => [
            amount(value.paid) > 0 && <span key={`${value.key}-paid`} className={`finance-metrics-chart__part finance-series--${value.key}`} style={{ flexGrow: amount(value.paid) }} />,
            amount(value.expected) > 0 && <span key={`${value.key}-expected`} className={`finance-metrics-chart__part finance-series--${value.key} ${value.estimated ? 'is-estimated' : 'is-expected'}`} style={{ flexGrow: amount(value.expected) }} />,
          ])}
        </span>
      </span>
      <span className="finance-metrics-chart__label">{month.label}</span>
    </button>)}
  </div>
}

/** «1,2 M» or «850 k»: the label above a bar. */
function shortAmount(value: number): string {
  if (value >= 1_000_000) return `${(value / 1_000_000).toLocaleString('es-AR', { maximumFractionDigits: 1 })} M`
  return `${Math.round(value / 1000).toLocaleString('es-AR')} k`
}

function MetricsLegend({ metrics }: { metrics: FinanceMetrics }) {
  return <div className="finance-legend finance-metrics__legend">
    {metrics.series.map((series) => <span key={series.key}><i className={`finance-swatch finance-series--${series.key}`} />{series.label}</span>)}
    <span><i className="finance-swatch finance-swatch--expected" />A pagar</span>
    <span><i className="finance-swatch finance-swatch--estimated" />Estimado</span>
  </div>
}

function MonthDetail({ month, metrics }: { month: MetricsMonth; metrics: FinanceMetrics }) {
  const label = (key: ExpenseKind) => metrics.series.find((series) => series.key === key)?.label ?? key
  const rows = month.values.filter((value) => amount(value.paid) > 0 || amount(value.expected) > 0)
  const status = month.projected ? 'Proyección' : month.current ? 'Este mes' : 'Pagado'
  return <FinanceCard title={month.longLabel} sub={`${status} · ${month.estimated ? '≈ ' : ''}${formatAmount(month.total, 'ARS', 0)}`}>
    {rows.length === 0 ? <p className="finance-empty">Nada pagado ni por pagar.</p> : <ul className="finance-pay-list" role="list">
      {rows.map((value) => <li key={value.key} className="finance-pay-row">
        <span className="finance-pay-row__main">
          <span className="finance-pay-row__name"><i className={`finance-swatch finance-series--${value.key}`} aria-hidden="true" /> {label(value.key)}</span>
          <span className="finance-pay-row__sub">
            {[
              amount(value.paid) > 0 ? `Pagado ${formatAmount(value.paid, 'ARS', 0)}` : null,
              amount(value.expected) > 0 ? `${value.estimated ? 'Estimado' : 'A pagar'} ${formatAmount(value.expected, 'ARS', 0)}` : null,
            ].filter(Boolean).join(' · ')}
          </span>
        </span>
        <span className="finance-pay-row__amount">{value.estimated ? '≈ ' : ''}{formatAmount(amount(value.paid) + amount(value.expected), 'ARS', 0)}</span>
      </li>)}
    </ul>}
  </FinanceCard>
}

/**
 * The chart alone, across the whole screen and lying down: the screen turns
 * when it can, and otherwise the chart turns on a phone held upright.
 */
function LandscapeChart({ metrics, selected, onSelect, onClose }: { metrics: FinanceMetrics; selected: string; onSelect: (month: string) => void; onClose: () => void }) {
  useEffect(() => {
    const orientation = screen.orientation as ScreenOrientation & { lock?: (orientation: 'landscape') => Promise<void> }
    let locked = false
    void document.documentElement.requestFullscreen?.()
      .then(() => orientation.lock?.('landscape'))
      .then(() => { locked = true })
      .catch(() => undefined)
    const onKey = (event: KeyboardEvent) => { if (event.key === 'Escape') onClose() }
    window.addEventListener('keydown', onKey)
    return () => {
      window.removeEventListener('keydown', onKey)
      if (locked) orientation.unlock?.()
      if (document.fullscreenElement) void document.exitFullscreen?.().catch(() => undefined)
    }
  }, [onClose])
  const month = metrics.months.find((item) => item.month === selected)
  return <div className="finance-landscape" role="dialog" aria-modal="true" aria-label="Cómo venís pagando, en horizontal">
    <div className="finance-landscape__stage">
      <div className="finance-landscape__head">
        <div>
          <h2>Cómo venís pagando</h2>
          {month && <p className="finance-card__sub">{month.longLabel}: {month.estimated ? '≈ ' : ''}{formatAmount(month.total, 'ARS', 0)}</p>}
        </div>
        <button type="button" className="finance-icon-button" aria-label="Cerrar" onClick={onClose}><X size={18} /></button>
      </div>
      <MetricsChart metrics={metrics} selected={selected} onSelect={onSelect} />
      <MetricsLegend metrics={metrics} />
    </div>
  </div>
}
