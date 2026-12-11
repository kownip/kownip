import type { ReactNode } from 'react'
import { ChevronIcon } from '../icons/ChevronIcon'
import './Fold.css'

/** The button that folds and unfolds a group: a chevron that points down while open, then the group's own
    heading as children. `label` is its accessible name ("Hide libraries on Studio"). */
export function FoldToggle({ open, label, onToggle, className, children }: { open: boolean; label: string; onToggle: () => void; className?: string; children?: ReactNode }) {
  return (
    <button type="button" className={`kow-fold${className ? ` ${className}` : ''}`} aria-expanded={open} aria-label={label} onClick={onToggle}>
      <ChevronIcon />
      {children}
    </button>
  )
}

/** What a FoldToggle folds: stays mounted and unfolds downward, folds upward, by animating its row track. */
export function Collapse({ open, children }: { open: boolean; children: ReactNode }) {
  return <div className="kow-collapse" data-open={open || undefined} inert={!open}><div>{children}</div></div>
}
