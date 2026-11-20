import type { ReactNode } from 'react'
import './FormRow.css'

/** One row of an editor, as in Sonarr and Radarr: the label in a column at the left (right-aligned, bold), the
    control beside it, then a hint and an error under the control. With `htmlFor` the label is a `<label>`;
    without it (a group of controls) the label is plain text with an id the control can point at. */
export function FormRow({ label, htmlFor, id, hint, hintFirst, error, children }: {
  label: string
  htmlFor?: string
  /** The id of the label text, for a control that has no id of its own. */
  id?: string
  hint?: ReactNode
  /** Show the hint above the control, as Sonarr does for the quality list. */
  hintFirst?: boolean
  error?: string
  children: ReactNode
}) {
  return (
    <div className="form-row">
      {htmlFor ? <label className="form-row-label" htmlFor={htmlFor}>{label}</label> : <span className="form-row-label" id={id}>{label}</span>}
      <div className="form-row-body">
        {hint && hintFirst && <p className="form-row-hint">{hint}</p>}
        {children}
        {hint && !hintFirst && <p className="form-row-hint">{hint}</p>}
        {error && <p className="form-error" role="alert">{error}</p>}
      </div>
    </div>
  )
}
