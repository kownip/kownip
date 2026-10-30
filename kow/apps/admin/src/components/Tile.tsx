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

/** A figure moss does not provide yet. Listed so the gap is visible (API.md, Requests to moss). */
export function PendingTile({ label }: { label: string }) {
  return (
    <Surface variant="pending" className="kow-tile kow-tile--pending" role="group" aria-label={label}>
      <span className="kow-tile-label">{label}</span>
      <span className="kow-tile-value">—</span>
      <span className="kow-tile-note">Not available yet</span>
    </Surface>
  )
}
