import type { ReactNode } from 'react'
import './Rows.css'

export interface RowsProps {
  className?: string
  /** The list's accessible name. */
  label?: string
  children?: ReactNode
}

/** A hairline-separated list inside a Surface: rows are plain text with a 1px surface-line
    separator, no opaque wells. Items are rendered as children `<li>`. */
export function Rows({ className, label, children }: RowsProps) {
  return <ul className={['kow-rows', className].filter(Boolean).join(' ')} aria-label={label}>{children}</ul>
}
