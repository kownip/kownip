import type { ReactNode } from 'react'
import './Charts.css'

/** One ranked entry: its name (text or a link), an optional line under it, the figure at the right in words, and the
    number the bar is drawn from. */
export interface BarItem { key: string; name: ReactNode; detail?: ReactNode; value: number; display: string }

/** A ranked list with a thin bar under each entry, longest first as given. It draws no surface: it sits in the card
    or panel that names it. The figures are text, so the list reads
    without the bars, which are decoration. `max` is the full length of a bar: the largest value, or a whole (100 for a
    share). `ordered` numbers the entries (a ranking); leave it off for a list in a fixed order. */
export function BarList({ label, items, max, ordered = false, empty }: {
  label: string
  items: BarItem[]
  max?: number
  ordered?: boolean
  empty: string
}) {
  if (items.length === 0) return <p className="chart-empty chart-empty-list">{empty}</p>
  const full = max ?? Math.max(0, ...items.map((i) => i.value))
  const List = ordered ? 'ol' : 'ul'
  return (
    <List className="chart-bars" aria-label={label} data-ordered={ordered || undefined}>
      {items.map((item) => (
        <li key={item.key} className="chart-bar-row">
          <span className="chart-bar-name">{item.name}</span>
          <span className="chart-bar-value">{item.display}</span>
          {item.detail && <span className="chart-bar-detail">{item.detail}</span>}
          <span className="chart-bar-track" aria-hidden="true">
            <span className="chart-bar-fill" style={{ inlineSize: `${full > 0 ? Math.min(100, (item.value / full) * 100).toFixed(1) : 0}%` }} />
          </span>
        </li>
      ))}
    </List>
  )
}
