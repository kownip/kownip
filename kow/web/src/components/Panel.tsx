import type { ReactNode } from 'react'
import { Surface } from './Surface'
import './Panel.css'

export interface PanelProps {
  /** Optional panel title, rendered as an h2 and used as the accessible name. */
  title?: string
  className?: string
  'aria-label'?: string
  children?: ReactNode
}

/** A quiet content panel for the dashboard and table screens. `title` renders the h2 and names the
    region; the panel itself is a Surface, not glass. */
export function Panel({ title, className, 'aria-label': ariaLabel, children }: PanelProps) {
  const cls = ['kow-panel', className].filter(Boolean).join(' ')
  return (
    <Surface as="section" variant="panel" className={cls} aria-label={ariaLabel ?? title}>
      {title && <h2 className="kow-panel-title">{title}</h2>}
      {children}
    </Surface>
  )
}
