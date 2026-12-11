import type { ReactNode } from 'react'
import { Surface } from './Surface'
import './Tile.css'

export interface TileProps {
  label: string
  value: ReactNode
  note?: ReactNode
  tone?: 'positive' | 'negative'
}

/** A small stat tile on the dashboard. */
export function Tile({ label, value, note, tone }: TileProps) {
  const cls = ['kow-tile', tone ? `kow-tile--${tone}` : ''].filter(Boolean).join(' ')
  return (
    <Surface variant="tile" className={cls} role="group" aria-label={label}>
      <span className="kow-tile-label">{label}</span>
      <span className="kow-tile-value">{value}</span>
      {note && <span className="kow-tile-note">{note}</span>}
    </Surface>
  )
}
