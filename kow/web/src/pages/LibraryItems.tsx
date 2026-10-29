import { useEffect, useRef } from 'react'
import { Link, useParams } from 'react-router'
import { useDashboard, useLibraries, useLibraryTitles, useRefreshLibraryMetadata, useScanLibrary } from '../api/hooks'
import type { Title } from '../api/client'
import { BackIcon, RefreshIcon, ScanIcon } from '../components/icons'
import { PosterGrid, PosterGridSkeleton, type PosterItem } from '../components/PosterGrid'
import { Tip, Toolbar, ToolGroup } from '../components/Toolbar'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { ErrorIcon } from './LibraryPanels'
import './pages.css'
import './Libraries.css'
import './LibraryItems.css'

const PAGE_AHEAD_PX = 600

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
  const itemsQ = useLibraryTitles(library, search)
  const scan = useScanLibrary()
  const refresh = useRefreshLibraryMetadata()
  const end = useRef<HTMLDivElement>(null)

  const items = (itemsQ.data?.pages ?? []).flatMap((page) => page.items)
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = itemsQ

  // Load the next page when the end of the wall is near, so scrolling never meets a button.
  useEffect(() => {
    const target = end.current
    if (!target || !hasNextPage || typeof IntersectionObserver === 'undefined') return
    const observer = new IntersectionObserver(
      (entries) => { if (entries.some((e) => e.isIntersecting) && !isFetchingNextPage) void fetchNextPage() },
      { rootMargin: `0px 0px ${PAGE_AHEAD_PX}px 0px` },
    )
    observer.observe(target)
    return () => observer.disconnect()
  }, [hasNextPage, isFetchingNextPage, fetchNextPage, items.length])

  const missing = libsQ.isSuccess && !library
  const failed = libsQ.isError || itemsQ.isError
  const loading = !missing && !failed && (libsQ.isPending || itemsQ.isPending)
  const noun = library?.kind === 'movies' ? 'movies' : 'series'
  const counts = dashQ.data?.library_counts?.find((c) => c.library_id === id)
  const total = library?.kind === 'movies' ? counts?.movies : counts?.series
  const count = loading || failed
    ? ''
    : search
      ? `${items.length}${hasNextPage ? '+' : ''} matching ${noun}`
      : `${total ?? items.length} ${noun}`

  return (
    <div className="list-page page-head library-page">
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
          <div ref={end} className="wall-end" aria-hidden="true" />
          {isFetchingNextPage && <p className="empty" role="status">Loading more…</p>}
        </>
      )}
    </div>
  )
}
