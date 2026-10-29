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
