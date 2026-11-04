import { useRef, useState } from 'react'
import { Link, useParams } from 'react-router'
import { useQuery } from '@tanstack/react-query'
import { ApiError, Menu, Panel, PlayIcon, getConfig, posterSrc, request, type components } from '@kow/shared'
import { Frame } from '../search/SearchPages'
import { TitleDetail, TitleLoading, type LoadedTitle } from './TitleDetail'
import { PROFILE, clock, loadProgress, resumeAt } from './playback'
import { demoTitle } from './demo'
import './TitlePages.css'

export { resumeAt }

type Movie = components['schemas']['Movie']
type Series = components['schemas']['Series']
type Library = components['schemas']['Library']
type Title = components['schemas']['Title']

/** A title id is a movie or a series; moss answers 404 for the other kind. */
async function loadTitle(id: string): Promise<LoadedTitle> {
  const demo = demoTitle(id)
  if (demo) return demo
  try {
    return { kind: 'movie', movie: await request<Movie>(`/api/v1/movies/${encodeURIComponent(id)}`) }
  } catch (err) {
    if (!(err instanceof ApiError) || err.status !== 404) throw err
    return { kind: 'series', series: await request<Series>(`/api/v1/series/${encodeURIComponent(id)}`) }
  }
}

/** The play button (moss search decision Q4): "Continue" from the saved position when there is one, with "Play
    from Beginning" in its menu; "Play" otherwise. It starts playback in a native video element, which plays
    moss's HLS stream where the browser supports it. */
export function PlayButton({ itemId, label }: { itemId: string; label: string }) {
  const progress = useQuery({ queryKey: ['progress', itemId], queryFn: () => loadProgress(itemId), retry: false })
  const [stream, setStream] = useState<{ url: string; from: number }>()
  const [problem, setProblem] = useState<string>()
  const video = useRef<HTMLVideoElement>(null)
  const at = resumeAt(progress.data ?? null)

  const play = async (from: number) => {
    setProblem(undefined)
    try {
      const res = await request<components['schemas']['PlaybackResponse']>(`/api/v1/items/${encodeURIComponent(itemId)}/playback`, {
        method: 'POST', body: { profile: PROFILE },
      })
      setStream({ url: `${getConfig().apiBase}${res.url}`, from })
    } catch (err) {
      setProblem(err instanceof ApiError ? `Can't play ${label}: ${err.message}` : `Can't play ${label}. Check that the server is reachable.`)
    }
  }

  return (
    <div className="tp-play">
      {at > 0 ? (
        <div className="tp-play-split" role="group" aria-label={`Play ${label}`}>
          <button type="button" className="btn primary" onClick={() => void play(at)}><PlayIcon />Continue <span className="tp-at">{clock(at)}</span></button>
          <Menu label="More ways to play" triggerClassName="btn primary tp-play-more" triggerLabel="More ways to play"
            items={[{ label: 'Play from Beginning', icon: <PlayIcon />, onSelect: () => void play(0) }]}>
            <span aria-hidden="true">▾</span>
          </Menu>
        </div>
      ) : (
        <button type="button" className="btn primary" onClick={() => void play(0)}><PlayIcon />Play</button>
      )}
      {problem && <p className="tp-error" role="alert">{problem}</p>}
      {stream && (
        <>
          {/* Captions come with the stream when moss serves them; there is no separate track file. */}
          {/* eslint-disable-next-line jsx-a11y/media-has-caption */}
          <video ref={video} className="tp-video" src={stream.url} controls autoPlay data-start={stream.from}
            onLoadedMetadata={(e) => { e.currentTarget.currentTime = stream.from / 1000 }}
            onError={() => {
              setStream(undefined)
              setProblem('This browser cannot play the stream here yet. Safari and iOS can; others need the KOW player.')
            }} />
        </>
      )}
    </div>
  )
}

/** `#/title/:id`: a movie or series in a library the user can see; `?episode=` marks an episode of a series. */
export function TitlePage() {
  const { id = '' } = useParams()
  const res = useQuery({ queryKey: ['title', id], queryFn: () => loadTitle(id), initialData: demoTitle(id), retry: false })
  if (res.data) return <TitleDetail title={res.data} />
  if (!res.isError) return <TitleLoading />
  return (
    <Frame title="Title">
      <p className="tp-error" role="alert">This title could not be found.</p>
    </Frame>
  )
}

/** `#/library/:id`: the titles of a library, alphabetical, as moss lists them. */
export function LibraryPage() {
  const { id = '' } = useParams()
  const lib = useQuery({ queryKey: ['library', id], queryFn: () => request<Library>(`/api/v1/libraries/${encodeURIComponent(id)}`), retry: false })
  const titles = useQuery({
    queryKey: ['library-titles', id],
    queryFn: () => request<{ items: Title[]; next_cursor: string | null }>(`/api/v1/libraries/${encodeURIComponent(id)}/titles?limit=200`),
    retry: false,
  })
  const base = getConfig().apiBase
  return (
    <Frame title={lib.data?.name ?? 'Library'}>
      {(lib.isError || titles.isError) && <p className="tp-error" role="alert">This library could not be found.</p>}
      {titles.data && (
        <Panel title={`${titles.data.items.length}${titles.data.next_cursor ? '+' : ''} titles`}>
          <ul className="tp-grid">
            {titles.data.items.map((t) => (
              <li key={t.id}>
                <Link to={`/title/${t.id}`} className="tp-card">
                  {t.poster_url ? <img src={posterSrc(t.poster_url, base)} alt="" loading="lazy" /> : <span className="tp-card-empty" />}
                  <b>{t.title}</b>
                  {t.year ? <span>{t.year}</span> : null}
                </Link>
              </li>
            ))}
          </ul>
        </Panel>
      )}
    </Frame>
  )
}
