import type { SVGProps } from 'react'

/** The mark inside a checkbox: a tick and a dash, drawn in a 16px box. Not in the 20px set: its
 *  stroke and size come from `Fields.css`, which also animates the two paths. */
export function CheckboxMarkIcon(props: SVGProps<SVGSVGElement>) {
  return (
    <svg viewBox="0 0 16 16" {...props}>
      <path className="kow-check-tick" d="M3.75 8.5l3 3 5.5-6.5" />
      <path className="kow-check-dash" d="M4.5 8h7" />
    </svg>
  )
}
