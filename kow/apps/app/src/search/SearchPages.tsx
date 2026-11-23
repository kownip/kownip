import { useEffect, useState, type FormEvent, type ReactNode } from 'react'
import { Link, useNavigate, useParams, useSearchParams } from 'react-router'
import { useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query'
import {
  ApiError, ErrorPanel, describeError, Panel, SearchIcon, getConfig, getTitleMetadata, posterSrc,
  rememberSearch, searchCatalog, searchHitPath, searchOnline, type SearchHit, type SearchKind,
} from '@kow/shared'
import { useLibraries } from '../home/useHomeRows'
import { AppShell } from '../AppShell'
import { RequestBox } from './RequestBox'
import './SearchPages.css'

/** The pages search opens: online results and a discovery title, in the client's browse frame (the left side rail). */
export function Frame({ title, children }: { title: string; children: ReactNode }) {
  return (
    <AppShell>
      <div className="sr-page">
        <h1>{title}</h1>
        {children}
      </div>
    </AppShell>
  )
}

/** Why online search did not answer, in words. */
function onlineProblem(error: unknown): string {
  if (error instanceof ApiError) {
    if (error.code === 'rate_limited') {
      return error.retryAfter ? `Too many online searches. Try again in ${error.retryAfter} seconds.` : 'Too many online searches. Try again in a minute.'
    }
    if (error.code === 'online_search_disabled') return 'Online search is turned off on this server.'
    if (error.code === 'no_providers') return 'No metadata provider is set up on this server.'
    if (error.code === 'provider_error') return 'The metadata providers did not answer. Try again later.'
  }
  return `Couldn't search online. ${describeError(error, '').message}`
}

function Result({ hit, onOpen }: { hit: SearchHit; onOpen: () => void }) {
  const poster = posterSrc(hit.poster_url, getConfig().apiBase)
  return (
    <li>
      <button type="button" className="sr-hit" onClick={onOpen}>
        {poster ? <img className="sr-poster" src={poster} alt="" loading="lazy" /> : <span className="sr-poster sr-poster--empty" />}
        <span className="sr-text">
          <b>{hit.title}</b>
          <span>{hit.subtitle}</span>
          {!hit.discovery && hit.kind !== 'library' && hit.kind !== 'setting' && <span className="sr-state is-owned">In {hit.library_name ?? 'your library'}</span>}
        </span>
      </button>
    </li>
  )
}

const KINDS = [
  { id: 'movie', label: 'Movies' },
  { id: 'series', label: 'Series' },
  { id: 'episode', label: 'Episodes' },
  { id: 'library', label: 'Libraries' },
] as const
const ONLINE_KINDS = ['movie', 'series']

/** The full search page searches the catalog and, when applicable, metadata providers. */
export function SearchPage() {
  const [params, setParams] = useSearchParams()
  const navigate = useNavigate()
  const libraries = useLibraries()
  const q = params.get('q')?.trim() ?? ''
  const kinds = (params.get('kind') ?? '').split(',').filter(Boolean)
  const libraryId = params.get('library') ?? ''
  const year = Number(params.get('year')) || undefined
  const [draft, setDraft] = useState(q)
  const [advanced, setAdvanced] = useState(kinds.length > 0 || !!libraryId || !!year)
  const patch = (changes: Record<string, string | undefined>) => {
    const next = new URLSearchParams(params)
    for (const [k, v] of Object.entries(changes)) { if (v) next.set(k, v); else next.delete(k) }
    setParams(next, { replace: true })
  }
  const submit = (e: FormEvent) => {
    e.preventDefault()
    const next = draft.trim()
    if (next) rememberSearch(next)
    patch({ q: next || undefined })
  }
  const toggleKind = (id: string) => patch({ kind: (kinds.includes(id) ? kinds.filter((k) => k !== id) : [...kinds, id]).join(',') || undefined })

  const owned = useInfiniteQuery({
    queryKey: ['search', 'page', q, kinds.join(','), libraryId],
    queryFn: ({ pageParam }) => searchCatalog({ q, kinds: kinds as SearchKind[], libraryId: libraryId || undefined, limit: 20, cursor: pageParam }),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
    enabled: q !== '',
    retry: false,
    staleTime: 30_000,
  })
  const onlineKinds = kinds.filter((k) => ONLINE_KINDS.includes(k)) as ('movie' | 'series')[]
  const searchProviders = !libraryId && (kinds.length === 0 || onlineKinds.length > 0)
  const res = useQuery({
    queryKey: ['search-online', q, onlineKinds.join(','), year],
    queryFn: () => searchOnline({ q, kinds: onlineKinds, year }),
    enabled: q !== '' && searchProviders,
    retry: false,
    staleTime: 5 * 60_000,
  })
  // moss stored what the providers returned, so cached type-ahead answers are out of date.
  const client = useQueryClient()
  useEffect(() => {
    if (res.data) void client.invalidateQueries({ queryKey: ['search'], refetchType: 'none' })
  }, [res.data, client])
  const failed = res.data?.providers.filter((p) => !p.ok) ?? []
  const hits = owned.data?.pages.flatMap((p) => p.items)
  const catalogIds = new Set(hits?.map((h) => `${h.kind}:${h.id}`))
  const onlineHits = res.data?.items.filter((h) => !catalogIds.has(`${h.kind}:${h.id}`))
  const open = (h: SearchHit) => { const path = searchHitPath(h); if (path) navigate(path) }
  return (
    <Frame title="Search">
      <form className="sr-form" role="search" onSubmit={submit}>
        <label className="sr-field"><SearchIcon /><input type="search" aria-label="Search" placeholder="Title, library or setting" value={draft} onChange={(e) => setDraft(e.target.value)} /></label>
        <button type="submit" className="btn primary">Search</button>
        <button type="button" className="btn" aria-expanded={advanced} aria-controls="sr-advanced" onClick={() => setAdvanced((v) => !v)}>Advanced</button>
      </form>
      {advanced && (
        <Panel title="Advanced search">
          <div className="sr-adv" id="sr-advanced">
            <fieldset className="sr-group">
              <legend>Type</legend>
              {KINDS.map((k) => {
                return (
                  <label key={k.id} className="sr-check">
                    <input type="checkbox" checked={kinds.includes(k.id)} onChange={() => toggleKind(k.id)} />{k.label}
                  </label>
                )
              })}
              <span className="sr-hint">None ticked searches every type.</span>
            </fieldset>
            <label className="sr-group">
              <span className="sr-legend">Library</span>
              <select value={libraryId} onChange={(e) => patch({ library: e.target.value || undefined })}>
                <option value="">All libraries</option>
                {libraries.map((l) => <option key={l.id} value={l.id}>{l.name}</option>)}
              </select>
            </label>
            <label className="sr-group">
              <span className="sr-legend">Year</span>
              <input type="number" inputMode="numeric" min={1870} max={2100} placeholder="Any" value={year ?? ''} onChange={(e) => patch({ year: e.target.value || undefined })} />
              <span className="sr-hint">Online results only.</span>
            </label>
          </div>
        </Panel>
      )}
      {!q && <p className="sr-hint">Type a title, library or setting. Open Advanced to narrow your search.</p>}
      {q && owned.isFetching && !owned.isFetchingNextPage && <p className="sr-hint" aria-live="polite">Searching for “{q}”…</p>}
      {q && owned.isError && <ErrorPanel error={owned.error} title="Couldn't search" onRetry={() => void owned.refetch()} />}
      {hits && (
        <Panel title={`Catalog results for “${q}”`}>
          {hits.length === 0
            ? <p className="sr-hint">Nothing found.</p>
            : (
              <ul className="sr-list">
                {hits.map((h) => <Result key={`${h.kind}:${h.id}`} hit={h} onOpen={() => open(h)} />)}
              </ul>
            )}
          {owned.hasNextPage && <button type="button" className="btn" disabled={owned.isFetchingNextPage} onClick={() => void owned.fetchNextPage()}>{owned.isFetchingNextPage ? 'Loading…' : 'Show more'}</button>}
        </Panel>
      )}
      {q && searchProviders && <Panel title="Online results">
        {res.isFetching && <p className="sr-hint" aria-live="polite">Searching online…</p>}
        {res.isError && <p className="sr-error" role="alert">{onlineProblem(res.error)}</p>}
        {failed.length > 0 && <p className="sr-hint">Not answered: {failed.map((p) => `${p.name} (${p.error ?? 'failed'})`).join(', ')}</p>}
        {onlineHits && (onlineHits.length === 0 ? <p className="sr-hint">No additional online results.</p> : <ul className="sr-list">{onlineHits.map((h) => <Result key={`${h.kind}:${h.id}`} hit={h} onOpen={() => open(h)} />)}</ul>)}
      </Panel>}
    </Frame>
  )
}

/** `#/discover/:id`: a title no library the user can see holds, as its provider describes it. */
export function DiscoverPage() {
  const { id = '' } = useParams()
  const res = useQuery({ queryKey: ['title-metadata', id], queryFn: () => getTitleMetadata(id), retry: false })
  const t = res.data
  const poster = posterSrc(t?.poster_url, getConfig().apiBase)
  return (
    <Frame title={t?.title ?? 'Title'}>
      {res.isError && <p className="sr-error" role="alert">This title could not be found.</p>}
      {t && (
        <Panel title="About">
          <div className="sr-detail">
            {poster && <img className="sr-cover" src={poster} alt="" />}
            <div>
              <p className="sr-meta">{[t.year, t.kind === 'series' ? 'Series' : 'Movie', t.genres.join(', ')].filter(Boolean).join(' · ')}</p>
              {t.original_title && t.original_title !== t.title && <p className="sr-hint">Original title: {t.original_title}</p>}
              {t.overview && <p>{t.overview}</p>}
              <p className="sr-hint">{t.library_items.length > 0 ? 'In one of your libraries.' : 'Not in your libraries.'} From {t.provider}.</p>
              {t.library_items.filter((i) => i.kind !== 'episode').slice(0, 1).map((i) => <Link key={i.id} className="btn" to={`/title/${i.id}`}>Open in your library</Link>)}
              {t.library_items.length === 0 && (t.kind === 'movie' || t.kind === 'series') && <RequestBox metadataId={t.id} kind={t.kind} />}
              {t.aliases.length > 0 && <p className="sr-hint">Also known as {t.aliases.map((a) => a.text).join(', ')}.</p>}
            </div>
          </div>
        </Panel>
      )}
    </Frame>
  )
}
