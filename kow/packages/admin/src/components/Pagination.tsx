import { ChevronIcon } from '@kow/shared'
import './Pagination.css'

/** Previous and next with where you are, for lists moss pages with opaque cursors (no jumping to page N).
    `pages` is the page count when it is known, e.g. from the library's total. */
export function Pagination({ label, page, pages, hasPrev, hasNext, busy = false, onPrev, onNext }: {
  label: string
  page: number
  pages?: number
  hasPrev: boolean
  hasNext: boolean
  busy?: boolean
  onPrev: () => void
  onNext: () => void
}) {
  // One page only: keep the pager's place ("Page 1 of 1") but drop the arrows, so choosing a bigger size doesn't change the layout.
  const single = !hasPrev && !hasNext
  return (
    <nav className="pager" aria-label={label} aria-busy={busy}>
      {!single && (
        <button type="button" className="btn pager-prev" disabled={!hasPrev} onClick={onPrev}>
          <ChevronIcon />Previous
        </button>
      )}
      <span className="pager-where" aria-live="polite">Page {page}{pages ? ` of ${pages}` : ''}</span>
      {!single && (
        <button type="button" className="btn pager-next" disabled={!hasNext} onClick={onNext}>
          Next<ChevronIcon />
        </button>
      )}
    </nav>
  )
}
