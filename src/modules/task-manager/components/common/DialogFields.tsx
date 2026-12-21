import type { ReactNode } from 'react'
import { Icon } from '../card/icons'

/** A label over its control. */
export function DialogField({ label, hint, wide = false, children }: { label: string; hint?: string; wide?: boolean; children: ReactNode }) {
  return (
    <label className={`tmd-field${wide ? ' is-wide' : ''}`}>
      <span className="tmd-label">{label}</span>
      {children}
      {hint ? <span className="tmd-hint">{hint}</span> : null}
    </label>
  )
}

export interface DialogOption {
  value: string
  label: string
}

/** The system's own list: it is the one a finger expects. */
export function DialogSelect({ value, options, onChange, ariaLabel, disabled }: {
  value: string
  options: DialogOption[]
  onChange: (value: string) => void
  ariaLabel?: string
  disabled?: boolean
}) {
  return (
    <span className="tmd-select">
      <select value={value} aria-label={ariaLabel} disabled={disabled} onChange={(event) => onChange(event.target.value)}>
        {options.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select>
      <Icon name="chevronDown" size={13} strokeWidth={2.4} />
    </span>
  )
}

export function DialogHeader({ title, subtitle, onClose }: { title: string; subtitle?: ReactNode; onClose: () => void }) {
  return (
    <header className="tmd-header">
      <div className="tmd-header-text">
        <h2>{title}</h2>
        {subtitle ? <p>{subtitle}</p> : null}
      </div>
      <button type="button" className="tmd-icon-button" aria-label="Cerrar" onClick={onClose}>
        <Icon name="x" size={16} />
      </button>
    </header>
  )
}
