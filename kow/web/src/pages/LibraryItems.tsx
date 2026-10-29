import { useEffect, useRef } from 'react'
import { Link, useParams } from 'react-router'
import { TITLES_PAGE_SIZE, useDashboard, useLibraries, useLibraryTitles, useRefreshLibraryMetadata, useScanLibrary } from '../api/hooks'
import type { Title } from '../api/client'
import { BackIcon, RefreshIcon, ScanIcon } from '../components/icons'
import { Pagination } from '../components/Pagination'
import { PosterGrid, PosterGridSkeleton, type PosterItem } from '../components/PosterGrid'
import { Tip, Toolbar, ToolGroup } from '../components/Toolbar'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { ErrorIcon } from './LibraryPanels'
import './pages.css'
import './Libraries.css'
import './LibraryItems.css'

const runtime = (seconds: number) => {
  const minutes = Math.round(seconds / 60)
  return minutes < 60 ? `${minutes} min` : `${Math.floor(minutes / 60)} h ${String(minutes % 60).padStart(2, '0')} min`
}

/** What a poster says under the title: year, then runtime for a movie, then the rating. */
function posterOf(item: Title): PosterItem {
  const bits = [
    item.year ? String(item.year) : undefined,
    item.kind === 'movie' && item.runtime_s ? runtime(item.runtime_s) : undefined,
    item.content_rating || undefined,
  ].filter(Boolean)
  return {
    id: item.id,
    title: item.title,
    detail: bits.join(' · ') || undefined,
    posterUrl: item.poster_url,
    flag: item.playable ? undefined : item.kind === 'movie' ? 'Not probed' : 'Not playable yet',
  }
}

/** One library's page: every movie or series in it as posters, searched by the header's search box. */
export function LibraryItems() {
  const { id } = useParams()
  const { query } = useGlobalSearch()
  const libsQ = useLibraries()
  const dashQ = useDashboard()
  const library = libsQ.data?.items.find((l) => l.id === id)
  const search = query.trim()
  const pager = useLibraryTitles(library, search)
  const itemsQ = pager.query
  const scan = useScanLibrary()
  const refresh = useRefreshLibraryMetadata()
  const root = useRef<HTMLDivElement>(null)

  const items = itemsQ.data?.items ?? []

  // A new page starts at the top of the wall, not wherever the pager was.
  const first = useRef(true)
  useEffect(() => {
    if (first.current) { first.current = false; return }
    root.current?.scrollIntoView?.({ block: 'start' })
  }, [pager.pageNumber])

  const missing = libsQ.isSuccess && !library
  const failed = libsQ.isError || itemsQ.isError
  const loading = !missing && !failed && (libsQ.isPending || itemsQ.isPending)
  const noun = library?.kind === 'movies' ? 'movies' : 'series'
  const counts = dashQ.data?.library_counts?.find((c) => c.library_id === id)
  const total = library?.kind === 'movies' ? counts?.movies : counts?.series
  const count = loading || failed
    ? ''
    : search
      ? `${items.length}${pager.hasNext ? '+' : ''} matching ${noun}`
      : `${total ?? items.length} ${noun}`

  return (
    <div className="list-page page-head library-page" ref={root}>
      <div className="title-row">
        <div className="title-stack">
          <Link className="crumb" to="/libraries"><BackIcon />Libraries</Link>
          <h1>{library?.name ?? (missing ? 'Library not found' : '')}</h1>
        </div>
      </div>

      {failed && (
        <div className="banner" role="alert">
          <ErrorIcon />
          <span>Can't reach moss, so this library's items can't be shown.</span>
          <button className="btn" type="button" onClick={() => { void libsQ.refetch(); void itemsQ.refetch() }}>Retry</button>
        </div>
      )}

      {missing ? (
        <p className="empty">There is no library with this id. It may have been removed.</p>
      ) : (
        <>
          <Toolbar
            label="Library items"
            lead={
              <>
                <span className="count">{count}</span>
                {library && <span className="toolbar-note mono" title={library.root_path}>{library.root_path}</span>}
              </>
            }
          >
            <ToolGroup>
              <button type="button" className="icon-btn" aria-label="Scan library" disabled={!library || scan.isPending} onClick={() => library && scan.mutate(library.id)}>
                <ScanIcon />
                <Tip>Scan library</Tip>
              </button>
              <button type="button" className="icon-btn" aria-label="Refresh metadata" disabled={!library || refresh.isPending} onClick={() => library && refresh.mutate(library.id)}>
                <RefreshIcon />
                <Tip end>Refresh metadata</Tip>
              </button>
            </ToolGroup>
          </Toolbar>

          {loading && <PosterGridSkeleton />}
          {!loading && !failed && library && items.length === 0 && (
            <p className="empty">
              {search ? `No ${noun} match "${search}".` : `This library has no ${noun} yet. Scan it to find some.`}
            </p>
          )}
          {library && items.length > 0 && <PosterGrid label={`${library.name} ${noun}`} items={items.map(posterOf)} />}
          {!failed && (
            <Pagination
              label={`${library?.name ?? 'Library'} pages`}
              page={pager.pageNumber}
              pages={!search && total ? Math.ceil(total / TITLES_PAGE_SIZE) : undefined}
              hasPrev={pager.hasPrev}
              hasNext={pager.hasNext}
              busy={itemsQ.isFetching}
              onPrev={pager.prev}
              onNext={pager.next}
            />
          )}
        </>
      )}
    </div>
  )
}
