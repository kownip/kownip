import { useEffect, useState, type FormEvent, type ReactNode } from 'react'
import { Link, useNavigate, useParams, useSearchParams } from 'react-router'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  AccountMenu, ApiError, Backdrop, GlobeIcon, Panel, SearchIcon, Shell, getConfig, getTitleMetadata, posterSrc,
  rememberSearch, searchHitPath, searchOnline, useAuth, type SearchHit,
} from '@kow/shared'
import './SearchPages.css'

/** The pages search opens: online results and a discovery title. They share the settings shell, as Preferences
    does, until the client has its own browse frame. */
export function Frame({ title, children }: { title: string; children: ReactNode }) {
  const navigate = useNavigate()
  const { state } = useAuth()
  const admin = state.status === 'signedIn' && state.user.is_admin
  return (
    <>
      <Backdrop />
      <Shell
        groups={[[{ to: '/search/online', label: 'Search online', icon: <GlobeIcon /> }]]}
        exit={{ href: '#/', label: 'Back to app' }}
        brandHref="#/"
        brandLabel="Back to app"
        account={
          <AccountMenu
            onPreferences={() => navigate('/preferences')}
            onKeyboard={() => navigate('/preferences/keyboard')}
            onSettings={admin ? () => navigate('/admin') : undefined}
          />
        }
      >
        <div className="sr-page">
          <h1>{title}</h1>
          {children}
        </div>
      </Shell>
    </>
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
  return "Couldn't search online. Check that the server is reachable and try again."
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
          {!hit.discovery && <span className="sr-state is-owned">In {hit.library_name ?? 'your library'}</span>}
        </span>
      </button>
    </li>
  )
}

/** `#/search/online?q=`: asks moss to search the metadata providers. Only an explicit search reaches them; what they
    return is stored, so type-ahead finds it afterwards (moss decision Q1a). */
export function OnlineSearchPage() {
  const [params, setParams] = useSearchParams()
  const navigate = useNavigate()
  const q = params.get('q')?.trim() ?? ''
  const [draft, setDraft] = useState(q)
  const res = useQuery({
    queryKey: ['search-online', q],
    queryFn: () => searchOnline({ q }),
    enabled: q !== '',
    retry: false,
    staleTime: 5 * 60_000,
  })
  // moss stored what the providers returned, so cached type-ahead answers are out of date.
  const client = useQueryClient()
  useEffect(() => {
    if (res.data) void client.invalidateQueries({ queryKey: ['search'] })
  }, [res.data, client])
  const submit = (e: FormEvent) => {
    e.preventDefault()
    const next = draft.trim()
    if (!next) return
    rememberSearch(next)
    setParams({ q: next })
  }
  const failed = res.data?.providers.filter((p) => !p.ok) ?? []
  return (
    <Frame title="Search online">
      <form className="sr-form" role="search" onSubmit={submit}>
        <label className="sr-field"><SearchIcon /><input type="search" aria-label="Search online" placeholder="Title of a movie or series" value={draft} onChange={(e) => setDraft(e.target.value)} /></label>
        <button type="submit" className="btn primary">Search</button>
      </form>
      {!q && <p className="sr-hint">Search the metadata providers for titles that are not in your libraries.</p>}
      {q && res.isFetching && <p className="sr-hint" aria-live="polite">Searching online for “{q}”…</p>}
      {q && res.isError && <p className="sr-error" role="alert">{onlineProblem(res.error)}</p>}
      {res.data && (
        <Panel title={`Results for “${q}”`}>
          {failed.length > 0 && <p className="sr-hint">Not answered: {failed.map((p) => `${p.name} (${p.error ?? 'failed'})`).join(', ')}</p>}
          {res.data.items.length === 0
            ? <p className="sr-hint">Nothing found.</p>
            : (
              <ul className="sr-list">
                {res.data.items.map((h) => (
                  <Result key={`${h.kind}:${h.id}`} hit={h} onOpen={() => { const path = searchHitPath(h); if (path) navigate(path) }} />
                ))}
              </ul>
            )}
        </Panel>
      )}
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
              {t.aliases.length > 0 && <p className="sr-hint">Also known as {t.aliases.map((a) => a.text).join(', ')}.</p>}
            </div>
          </div>
        </Panel>
      )}
    </Frame>
  )
}
