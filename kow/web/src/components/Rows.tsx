import type { ReactNode } from 'react'
import './Rows.css'

export interface RowsProps {
  className?: string
  children?: ReactNode
}

/** A hairline-separated list on glass: rows are plain text with a 1px fading separator like the
    Libraries table rows, no opaque wells. Items are rendered as children `<li>`. */
export function Rows({ className, children }: RowsProps) {
  return <ul className={['kow-rows', className].filter(Boolean).join(' ')}>{children}</ul>
}
