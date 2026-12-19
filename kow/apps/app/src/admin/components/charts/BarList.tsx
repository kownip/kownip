import type { ReactNode } from 'react'
import { Bar } from './Meter'

/** One ranked entry: its name (text or a link), an optional line under it, the figure at the right in words, and the
    number the bar is drawn from. */
export interface BarItem { key: string; name: ReactNode; detail?: ReactNode; value: number; display: string }

/** A ranked list with a thin bar for each entry, longest first as given. On a narrow card the bar is under the name; on
    a wide one the name, the bar and the figure share a line, and all bars start at the same place. It draws no surface:
    it sits in the card or panel that names it. The figures are text, so the list reads without the bars, which are
    decoration. `max` is a whole the values are parts of (100 for a share), and draws the rest of each bar; without it the
    largest value is the longest bar. `ordered` numbers the entries (a ranking); leave it off for a list in a fixed order.
    `compact` is for a small box such as a widget: closer rows, and no detail lines. */
export function BarList({ label, items, max, ordered = false, empty, compact }: {
  label: string
  items: BarItem[]
  max?: number
  ordered?: boolean
  empty: string
  compact?: boolean
}) {
  if (items.length === 0) return <p className="chart-empty chart-empty-list">{empty}</p>
  const full = max ?? Math.max(0, ...items.map((i) => i.value))
  const List = ordered ? 'ol' : 'ul'
  return (
    <div className="chart-bars-box" data-compact={compact || undefined}>
      <List className="chart-bars" aria-label={label} data-ordered={ordered || undefined}>
        {items.map((item) => (
          <li key={item.key} className="chart-bar-row">
            <span className="chart-bar-name">{item.name}</span>
            <span className="chart-bar-value">{item.display}</span>
            {item.detail && !compact && <span className="chart-bar-detail">{item.detail}</span>}
            <Bar share={full > 0 ? item.value / full : 0} track={max !== undefined} />
          </li>
        ))}
      </List>
    </div>
  )
}
