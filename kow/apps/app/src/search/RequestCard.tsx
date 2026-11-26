// The quick info card a search result opens for a title that no library holds: poster, title, year, rating, runtime,
// genres, a short overview, and whether it is in a library or already requested. A title that is not requested has
// two actions: Quick request (only `metadata_id`, so moss takes every default and searches now) and Request…, which
// opens the Request dialog. The Discover page has the same two actions (RequestActions).
import { useState } from 'react'
import { Link } from 'react-router'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { getConfig, getTitleMetadata, posterSrc, useToast, type SearchHit } from '@kow/shared'
import { TitleDialog } from '../title/TitleDialog'
import { RequestDialog } from './RequestDialog'
import { MY_REQUESTS_KEY, STATE_TEXT, createRequest, loadMyRequests, openRequest, recordCreated, requestRefusal } from './requests'
import './RequestDialog.css'

/** The caller's open request for the title, and the quick request (only `metadata_id`). */
function useRequestFlow(metadataId: string) {
  const client = useQueryClient()
  const toast = useToast()
  const mine = useQuery({ queryKey: MY_REQUESTS_KEY, queryFn: loadMyRequests, retry: false, staleTime: 30_000 })
  const quick = useMutation({
    mutationFn: () => createRequest({ metadata_id: metadataId }),
    onSuccess: (created) => { recordCreated(client, created); toast(STATE_TEXT[created.state]) },
  })
  return { open: openRequest(mine.data?.items, metadataId), loading: mine.isPending, quick }
}

/** "2h 15m", or "48m". */
export function formatRuntime(seconds: number | undefined): string | undefined {
  if (!seconds) return undefined
  const m = Math.round(seconds / 60)
  return m >= 60 ? `${Math.floor(m / 60)}h${m % 60 ? ` ${m % 60}m` : ''}` : `${m}m`
}

export function RequestCard({ hit, onClose }: { hit: SearchHit; onClose: () => void }) {
  const meta = useQuery({ queryKey: ['title-metadata', hit.id], queryFn: () => getTitleMetadata(hit.id), retry: false })
  const flow = useRequestFlow(hit.id)
  const [granular, setGranular] = useState(false)
  const t = meta.data
  const name = t?.title ?? hit.title
  const kind = t?.kind ?? hit.kind
  const owned = t?.library_items.find((i) => i.kind !== 'episode')
  const state = owned ? 'available' : flow.open ? 'requested' : 'none'
  const poster = posterSrc(t?.poster_url ?? hit.poster_url, getConfig().apiBase)

  if (granular) return <RequestDialog metadataId={hit.id} title={name} onClose={() => setGranular(false)} />

  const facts = [t?.year ?? hit.year, kind === 'series' ? 'Series' : 'Movie', t?.content_rating, formatRuntime(t?.runtime_s)].filter(Boolean)
  const stateText = state === 'available' ? 'In your library.' : flow.open ? STATE_TEXT[flow.open.state] : 'Not in your library. Not requested.'
  const busy = meta.isPending || flow.loading || flow.quick.isPending

  const footer = state === 'available' ? (
    <>
      <button type="button" className="btn" onClick={onClose}>Close</button>
      <Link className="btn primary" to={`/title/${owned!.id}`} onClick={onClose}>Open</Link>
    </>
  ) : state === 'requested' ? (
    <button type="button" className="btn" onClick={onClose}>Close</button>
  ) : (
    <>
      {flow.quick.isError && <p className="tdf-error drawer-foot-start" role="alert">{requestRefusal(flow.quick.error)}</p>}
      <button type="button" className="btn" disabled={busy} onClick={() => setGranular(true)}>Request…</button>
      <button type="button" className="btn primary" disabled={busy} onClick={() => flow.quick.mutate()}>
        {flow.quick.isPending ? 'Requesting…' : 'Quick request'}
      </button>
    </>
  )

  return (
    <TitleDialog title={name} footer={footer} onClose={onClose} className="rqd">
      <div className="rqc">
        {poster ? <img className="rqc-poster" src={poster} alt="" /> : <span className="rqc-poster" />}
        <div className="rqc-text">
          <p className="rqc-meta">{facts.join(' · ')}</p>
          {t && t.genres.length > 0 && <p className="rqc-genres">{t.genres.join(', ')}</p>}
          {meta.isError && <p className="tdf-note" role="alert">The details could not be loaded.</p>}
          {t?.overview && <p className="rqc-overview">{t.overview}</p>}
          <p className="rqc-state" data-state={state} role="status">{stateText}</p>
        </div>
      </div>
    </TitleDialog>
  )
}

/** The request actions of the Discover page: the open request's state, or Quick request and Request…. */
export function RequestActions({ metadataId, title }: { metadataId: string; title: string }) {
  const flow = useRequestFlow(metadataId)
  const [granular, setGranular] = useState(false)
  if (flow.loading) return null
  if (flow.open) return <p className="sr-hint" role="status">{STATE_TEXT[flow.open.state]}</p>
  return (
    <div className="rqa">
      <button type="button" className="btn primary" disabled={flow.quick.isPending} onClick={() => flow.quick.mutate()}>
        {flow.quick.isPending ? 'Requesting…' : 'Quick request'}
      </button>
      <button type="button" className="btn" disabled={flow.quick.isPending} onClick={() => setGranular(true)}>Request…</button>
      {flow.quick.isError && <p className="sr-error" role="alert">{requestRefusal(flow.quick.error)}</p>}
      {granular && <RequestDialog metadataId={metadataId} title={title} onClose={() => setGranular(false)} />}
    </div>
  )
}
