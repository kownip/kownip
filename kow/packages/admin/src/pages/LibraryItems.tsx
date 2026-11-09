import { Pagination } from '../components/Pagination'
import { useEffect, useRef, useState } from 'react'
import { useParams } from 'react-router'
import { Link } from '../router'
import {
  mutationMessage,
  TITLE_PAGE_SIZES,
  TITLES_PAGE_SIZE,
  UNLIMITED_MAX_ITEMS,
  useDashboard,
  useLibraries,
  useLibraryTitles,
  useRefreshLibraryMetadata,
  useRefreshTitle,
  useScanLibrary,
  type TitlePageSize,
} from '../api/hooks'
import type { Title } from '../api/client'
import {
  ConfirmDialog,
  BackIcon,
  ErrorIcon,
  RefreshIcon,
  ScanIcon,
  Menu,
  type MenuEntry,
  PosterGrid,
  PosterGridSkeleton,
  type PosterItem,
} from '@kow/shared'
import { Tip, Toolbar, ToolGroup } from '../components/Toolbar'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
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

/** The confirmation waiting to run: scan, refresh metadata, or none. */
type PendingConfirm = 'scan' | 'refresh' | null

/** One library's page: every movie or series in it as posters, searched by the header's search box. */
export function LibraryItems() {
  const { id } = useParams()
  const { query } = useGlobalSearch()
  const libsQ = useLibraries()
  const dashQ = useDashboard()
  const library = libsQ.data?.items.find((l) => l.id === id)
  const search = query.trim()
  const [pageSize, setPageSize] = useState<TitlePageSize>(TITLES_PAGE_SIZE)
  const pager = useLibraryTitles(library, search, pageSize)
  const itemsQ = pager.query
  const scan = useScanLibrary()
  const refresh = useRefreshLibraryMetadata()
  const refreshTitle = useRefreshTitle()
  const root = useRef<HTMLDivElement>(null)
  const [confirm, setConfirm] = useState<PendingConfirm>(null)
  const [confirmError, setConfirmError] = useState<string | null>(null)

  const items = itemsQ.data?.items ?? []

  // A new page starts at the top of the wall, not wherever the pager was; so does a new page size.
  const first = useRef(true)
  useEffect(() => {
    if (first.current) { first.current = false; return }
    root.current?.scrollIntoView?.({ block: 'start' })
  }, [pager.pageNumber, pageSize])

  const missing = libsQ.isSuccess && !library
  const failed = libsQ.isError || itemsQ.isError
  const loading = !missing && !failed && (libsQ.isPending || itemsQ.isPending)
  const noun = library?.kind === 'movies' ? 'movies' : 'series'
  const counts = dashQ.data?.library_counts?.find((c) => c.library_id === id)
  const total = library?.kind === 'movies' ? counts?.movies : counts?.series
  // keepPreviousData holds the page we left while a new size (or the Unlimited walk) loads, so the
  // header must not present that stale page's count as the library's total.
  const stale = itemsQ.isPlaceholderData
  const count = loading || failed
    ? ''
    : search
      ? stale ? `matching ${noun}…` : `${items.length}${pager.hasNext ? '+' : ''} matching ${noun}`
      : pager.unlimited
        ? stale ? (total !== undefined ? `${total} ${noun}` : `${noun}…`) : `${items.length} ${noun}`
        : `${total ?? items.length} ${noun}`

  const sizeItems: MenuEntry[] = TITLE_PAGE_SIZES.map((size) => ({
    label: size === 'all' ? 'Unlimited' : `${size} per page`,
    checked: size === pageSize,
    onSelect: () => setPageSize(size),
  }))

  const openScan = () => {
    setConfirmError(null)
    setConfirm('scan')
  }

  const openRefresh = () => {
    setConfirmError(null)
    setConfirm('refresh')
  }

  const startScan = async () => {
    if (!library) return
    setConfirmError(null)
    try {
      await scan.mutateAsync(library.id)
      setConfirm(null)
    } catch (error) {
      setConfirmError(mutationMessage(error, 'scan'))
    }
  }

  const startRefresh = async () => {
    if (!library) return
    setConfirmError(null)
    try {
      await refresh.mutateAsync(library.id)
      setConfirm(null)
    } catch (error) {
      setConfirmError(mutationMessage(error, 'metadata'))
    }
  }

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
              <button type="button" className="icon-btn" aria-label="Scan library" disabled={!library || scan.isPending} onClick={openScan}>
                <ScanIcon />
                <Tip>Scan library</Tip>
              </button>
              <button type="button" className="icon-btn" aria-label="Refresh metadata" disabled={!library || refresh.isPending} onClick={openRefresh}>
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
          {library && items.length > 0 && <PosterGrid
            label={`${library.name} ${noun}`}
            items={items.map(posterOf)}
            action={(poster) => {
              const title = items.find((item) => item.id === poster.id)
              const metadataID = title?.metadata_id
              return <button
                className="btn"
                type="button"
                aria-label={`Refresh metadata for ${poster.title}`}
                title={metadataID ? 'Refresh metadata' : 'No linked metadata to refresh'}
                disabled={!metadataID || refreshTitle.isPending}
                onClick={() => { if (metadataID) refreshTitle.mutate(metadataID) }}
              >Refresh metadata</button>
            }}
          />}
          {!failed && library && items.length > 0 && (
            <div className="pager-row">
              <Pagination
                label={`${library.name} pages`}
                page={pager.pageNumber}
                pages={pager.unlimited || pageSize === 'all' ? 1 : !search && total ? Math.ceil(total / pageSize) : undefined}
                hasPrev={pager.hasPrev}
                hasNext={pager.hasNext}
                busy={itemsQ.isFetching}
                onPrev={pager.prev}
                onNext={pager.next}
              />
              <Menu
                label="Titles per page"
                triggerClassName="pager-size"
                triggerTitle="Titles per page"
                selection="single"
                items={sizeItems}
              >
                {pageSize === 'all' ? 'Unlimited' : `${pageSize} per page`}
              </Menu>
            </div>
          )}
          {pager.capped && (
            <p className="pager-note" role="status">
              Showing the first {UNLIMITED_MAX_ITEMS.toLocaleString()} items — the rest need a page size.{' '}
              <button type="button" className="btn pager-note-btn" onClick={() => setPageSize(200)}>Use a paged list</button>
            </p>
          )}

          {confirm === 'scan' && library && (
            <ConfirmDialog
              layer="page"
              title={`Scan ${library.name}?`}
              confirmLabel="Scan"
              pendingLabel="Scanning…"
              pending={scan.isPending}
              onConfirm={() => { void startScan() }}
              onCancel={() => setConfirm(null)}
            >
              <p>Walks the library's folder, adding, updating and removing items. This can take a while.</p>
              {confirmError && <div className="confirm-error" role="alert"><p>{confirmError}</p></div>}
            </ConfirmDialog>
          )}

          {confirm === 'refresh' && library && (
            <ConfirmDialog
              layer="page"
              title={`Refresh metadata for ${library.name}?`}
              confirmLabel="Refresh metadata"
              pendingLabel="Refreshing…"
              pending={refresh.isPending}
              onConfirm={() => { void startRefresh() }}
              onCancel={() => setConfirm(null)}
            >
              <p>Matches every item against the metadata providers. This can take a while.</p>
              {confirmError && <div className="confirm-error" role="alert"><p>{confirmError}</p></div>}
            </ConfirmDialog>
          )}
        </>
      )}
    </div>
  )
}
