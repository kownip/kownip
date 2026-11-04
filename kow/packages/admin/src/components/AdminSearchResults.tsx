import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { keepPreviousData, useQuery } from '@tanstack/react-query'
import { adminSearch, type AdminSearchHit } from '@kow/shared'
import { Link } from '../router'
import './AdminSearchResults.css'

const DEBOUNCE_MS = 180

/** Where a moss admin search hit opens in the portal. moss names pages and settings by registry key
    (`admin.pages.users`, `admin.settings.jobs.concurrency`); the portal maps them to its routes. */
export function adminHitPath(hit: AdminSearchHit): string {
  switch (hit.kind) {
    case 'page': {
      const page = hit.id.replace(/^admin\.pages\./, '')
      if (page === 'roles') return '/users'
      if (page === 'activity' || page === 'streams') return '/dashboard'
      return `/${page}`
    }
    case 'setting':
      return '/settings'
    case 'user':
    case 'role':
      return '/users'
    case 'file':
      return '/libraries'
    case 'job':
      return `/jobs/${hit.id}`
    default:
      return '/dashboard'
  }
}

const GROUPS: Record<string, string> = {
  page: 'Pages', setting: 'Settings', user: 'Users', role: 'Roles', file: 'Files', job: 'Jobs',
}

/** The admin search's results under the header field: moss `GET /api/v1/admin/search`, grouped by kind. The field
    still filters the page it is on; this adds the rest of the portal. */
export function AdminSearchResults({ query, onOpen }: { query: string; onOpen: () => void }) {
  const q = query.trim()
  const [debounced, setDebounced] = useState(q)
  useEffect(() => {
    const id = setTimeout(() => setDebounced(q), DEBOUNCE_MS)
    return () => clearTimeout(id)
  }, [q])
  const res = useQuery({
    queryKey: ['admin-search', debounced],
    queryFn: () => adminSearch(debounced),
    enabled: debounced !== '',
    placeholderData: keepPreviousData,
    staleTime: 15_000,
    retry: false,
  })
  // On a phone the header clips what it holds, so the list is fixed under the field's measured bottom edge.
  const box = useRef<HTMLDivElement>(null)
  const [top, setTop] = useState<number>()
  useLayoutEffect(() => {
    const field = box.current?.parentElement?.querySelector('.hs-field')
    if (field) setTop(field.getBoundingClientRect().bottom + 8)
  }, [q])
  if (!q) return null
  const items = res.data?.items ?? []
  // A group heading goes on the first hit of each kind.
  const heads = items.map((h, i) => (i === 0 || items[i - 1]!.kind !== h.kind ? GROUPS[h.kind] ?? h.kind : null))
  return (
    <div ref={box} className="hs-results" data-material="menu" role="listbox" aria-label="Search results"
      style={top === undefined ? undefined : ({ '--hs-top': `${top}px` } as CSSProperties)}>
      {res.isError && <p className="hs-empty">Search is unavailable.</p>}
      {!res.isError && items.length === 0 && <p className="hs-empty">{res.isFetching || q !== debounced ? 'Searching…' : 'Nothing found elsewhere.'}</p>}
      {items.map((h, i) => {
        const head = heads[i]
        return (
          <div key={`${h.kind}:${h.id}`}>
            {head && <p className="hs-group">{head}</p>}
            <Link role="option" aria-selected={false} className="hs-hit" to={adminHitPath(h)} onClick={onOpen}>
              <b>{h.title}</b>
              <span>{h.subtitle}</span>
            </Link>
          </div>
        )
      })}
    </div>
  )
}
