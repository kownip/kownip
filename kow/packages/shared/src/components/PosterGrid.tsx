import { useState, type ReactNode } from 'react'
import { getConfig } from '../config'
import './PosterGrid.css'

export interface PosterItem {
  id: string
  title: string
  /** One quiet line under the title: year, runtime, rating. */
  detail?: string
  /** A path on moss, as moss reports it. */
  posterUrl?: string
  /** A short marker on the poster, e.g. when the item cannot play yet. */
  flag?: string
}

/** A poster, or the title's first letter when there is none or it fails to load: moss serves art only after a
    metadata fetch, so a library often starts with none. */
function Poster({ item }: { item: PosterItem }) {
  const [failed, setFailed] = useState(false)
  const src = item.posterUrl && !failed ? `${getConfig().apiBase}${item.posterUrl}` : undefined
  return (
    <span className="poster">
      {src ? (
        <img src={src} alt="" loading="lazy" decoding="async" onError={() => setFailed(true)} />
      ) : (
        <span className="poster-blank" aria-hidden="true">{item.title.trim().charAt(0).toUpperCase()}</span>
      )}
      {item.flag && <span className="poster-flag">{item.flag}</span>}
    </span>
  )
}

/** The items of a library as a wall of posters, in the order given. The grid fills the page's width; a phone
    shows two across. Cards are not links yet: moss items have no page in KOW. */
export function PosterGrid({ items, label, action }: { items: PosterItem[]; label: string; action?: (item: PosterItem) => ReactNode }) {
  return (
    <ul className="poster-grid" aria-label={label}>
      {items.map((item) => (
        <li key={item.id} className="poster-card">
          <Poster item={item} />
          <span className="poster-title" title={item.title}>{item.title}</span>
          {item.detail && <span className="poster-detail" title={item.detail}>{item.detail}</span>}
          {action?.(item)}
        </li>
      ))}
    </ul>
  )
}

/** One row of posters that scrolls sideways, for a preview of what a library holds: the same cell as the grid,
    at a fixed width. `end` is a last cell after the posters (a link to the rest). */
export function PosterStrip({ items, label, end }: { items: PosterItem[]; label: string; end?: ReactNode }) {
  return (
    <ul className="poster-strip" aria-label={label}>
      {items.map((item) => (
        <li key={item.id} className="poster-card">
          <Poster item={item} />
          <span className="poster-title" title={item.title}>{item.title}</span>
          {item.detail && <span className="poster-detail" title={item.detail}>{item.detail}</span>}
        </li>
      ))}
      {end && <li className="poster-card poster-end">{end}</li>}
    </ul>
  )
}

/** The grid's loading state: the same cells, quiet. */
export function PosterGridSkeleton({ count = 12 }: { count?: number }) {
  return (
    <ul className="poster-grid" aria-hidden="true">
      {Array.from({ length: count }, (_, n) => (
        <li key={n} className="poster-card">
          <span className="poster poster-sk" />
          <span className="poster-sk-line" />
        </li>
      ))}
    </ul>
  )
}
