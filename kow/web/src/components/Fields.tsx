import { useId, type InputHTMLAttributes } from 'react'
import './Fields.css'

/** A text or number field at the control height. Label it with `aria-label` or an outer label. */
export function TextInput({ className, ...rest }: InputHTMLAttributes<HTMLInputElement>) {
  return <input className={['kow-input', className].filter(Boolean).join(' ')} {...rest} />
}

/** A short set of exclusive choices drawn as one pill, with the chosen one filled. It is a radio group, so
    arrows move and select. More than four options belong in a menu, not here. */
export function Segmented({
  label, options, value, disabled = false, onChange,
}: {
  label: string
  options: string[]
  value: string
  disabled?: boolean
  onChange: (value: string) => void
}) {
  const name = useId()
  return (
    <div className="kow-segmented" role="radiogroup" aria-label={label}>
      {options.map((option) => (
        <label key={option}>
          <input
            type="radio"
            name={name}
            value={option}
            checked={option === value}
            disabled={disabled}
            onChange={() => onChange(option)}
          />
          <span>{option}</span>
        </label>
      ))}
    </div>
  )
}

/** An on/off switch with its label. A button, so Space and Enter work natively. */
export function Switch({ label, checked, disabled = false, onChange }: { label: string; checked: boolean; disabled?: boolean; onChange: (checked: boolean) => void }) {
  return (
    <button type="button" role="switch" aria-checked={checked} disabled={disabled} className="kow-switch" onClick={() => onChange(!checked)}>
      <span className="kow-switch-track" aria-hidden="true"><span className="kow-switch-thumb" /></span>
      <span className="kow-switch-label">{label}</span>
    </button>
  )
}

export interface Choice { value: string; label: string; hint?: string; disabled?: boolean }

/** A vertical single-select list (radio group) for choices that need a hint or can be unavailable. Use Segmented for a short row. */
export function ChoiceList({ label, choices, value, onChange }: { label: string; choices: Choice[]; value: string; onChange: (value: string) => void }) {
  const name = useId()
  return (
    <div className="kow-choices" role="radiogroup" aria-label={label}>
      {choices.map((c) => (
        <label key={c.value} className="kow-choice" data-disabled={c.disabled || undefined}>
          <input type="radio" name={name} value={c.value} checked={c.value === value} disabled={c.disabled} onChange={() => onChange(c.value)} />
          <span className="kow-choice-label">{c.label}</span>
          {c.hint && <span className="kow-choice-hint">{c.hint}</span>}
        </label>
      ))}
    </div>
  )
}
