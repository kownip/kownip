import type { ReactNode } from 'react'
import { Glass } from './Glass'
import './Panel.css'

export interface PanelProps {
  /** Optional panel title, rendered as an h2 and used as the accessible name. */
  title?: string
  /** Add the header vignette and fading divider for table-style panels. */
  header?: boolean
  className?: string
  'aria-label'?: string
  children?: ReactNode
}

/** A glass panel for the dashboard and table screens. `title` renders the h2; `header` adds the
    vignette and divider the Libraries table panel has. */
export function Panel({ title, header, className, 'aria-label': ariaLabel, children }: PanelProps) {
  const cls = ['kow-panel', header ? 'kow-panel--header' : '', className].filter(Boolean).join(' ')
  return (
    <Glass as="section" variant="panel" className={cls} aria-label={ariaLabel ?? title}>
      {title && <h2 className="kow-panel-title">{title}</h2>}
      {children}
    </Glass>
  )
}
