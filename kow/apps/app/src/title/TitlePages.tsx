import { useRef, useState } from 'react'
import { useLocation, useParams } from 'react-router'
import { useQuery } from '@tanstack/react-query'
import { ApiError, Menu, PlayIcon, getConfig, request, type components } from '@kow/shared'
import { Frame } from '../search/SearchPages'
import { TitleDetail, TitleLoading } from './TitleDetail'
import { PROFILE, clock, loadProgress, resumeAt } from './playback'
import { demoTitle } from './demo'
import { loadTitle } from './prefetch'
import './TitlePages.css'

export { resumeAt }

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
              setProblem('This browser cannot play the stream here yet. Safari and iOS can; others need the kownip player.')
            }} />
        </>
      )}
    </div>
  )
}

/** `#/title/:id`: a movie or series in a library the user can see; `?episode=` marks an episode of a series. */
export function TitlePage() {
  const { id = '' } = useParams()
  const arrival = useLocation().state as { collapseHero?: boolean } | null
  const startCollapsed = arrival?.collapseHero === true
  const res = useQuery({ queryKey: ['title', id], queryFn: () => loadTitle(id), initialData: demoTitle(id), retry: false })
  if (res.data) return <TitleDetail key={id} title={res.data} startCollapsed={startCollapsed && res.data.kind === 'series'} />
  if (!res.isError) return <TitleLoading collapsed={startCollapsed} />
  return (
    <Frame title="Title">
      <p className="tp-error" role="alert">This title could not be found.</p>
    </Frame>
  )
}
