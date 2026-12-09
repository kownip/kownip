import { useEffect, useEffectEvent, useState, type RefObject } from 'react'
import { SubtitleCue, type SubtitleStyle } from '@kow/shared'
import { activeAt, addCues, NO_CUES, type AssCue, type AssTrack } from './ass'
import { startFeed, type SubtitleSegments } from './feed'

/** Turns a track's segments into cues. One reader serves one feed: it remembers the cues it has seen, because a cue can come
    twice (a lookback segment fetched again). */
export interface CueReader {
  /** The script header, before any segment (ASS only). */
  header?: (text: string) => void
  /** The cues of one segment not seen before, and how many cues the segment holds in all. */
  read: (text: string) => { fresh: AssCue[]; total: number }
}

/** The cues of a track fed by segments, growing as the segments arrive. A new `segments` starts again from no cues.
    `reader` is a constant of its module: a new one starts the feed again. */
export function useFeedTrack(
  video: RefObject<HTMLVideoElement | null>,
  segments: SubtitleSegments,
  reader: () => CueReader,
  onFail: () => void,
): AssTrack {
  const [loaded, setLoaded] = useState<{ segments: SubtitleSegments; track: AssTrack }>()
  const fail = useEffectEvent(onFail)
  useEffect(() => {
    const el = video.current
    if (!el) return
    const abort = new AbortController()
    const read = reader()
    let track = NO_CUES
    startFeed({
      video: el,
      segments,
      signal: abort.signal,
      onHeader: read.header,
      onSegment: (text) => {
        const { fresh, total } = read.read(text)
        if (fresh.length) { track = addCues(track, fresh); setLoaded({ segments, track }) }
        return total
      },
      onFail: () => fail(),
    })
    return () => abort.abort()
  }, [video, segments, reader])
  return loaded?.segments === segments ? loaded.track : NO_CUES
}

interface ViewerCuesProps {
  video: RefObject<HTMLVideoElement | null>
  track: AssTrack
  style: SubtitleStyle
}

/** Cues drawn in the viewer's saved subtitle design, top and bottom apart. */
export function ViewerCues({ video, track, style }: ViewerCuesProps) {
  const [now, setNow] = useState({ bottom: '', top: '' })

  // `timeupdate` is too coarse for cues (about four a second), so the clock is read every frame while the picture plays, and
  // on the events that move it while it does not.
  useEffect(() => {
    const el = video.current
    if (!el) return
    let raf = 0
    const read = () => {
      const t = activeAt(track, el.currentTime)
      setNow((n) => (n.bottom === t.bottom && n.top === t.top ? n : t))
    }
    const loop = () => { read(); raf = el.paused ? 0 : requestAnimationFrame(loop) }
    const start = () => { cancelAnimationFrame(raf); loop() }
    for (const e of ['play', 'playing', 'seeked', 'timeupdate', 'pause']) el.addEventListener(e, start)
    start()
    return () => {
      cancelAnimationFrame(raf)
      for (const e of ['play', 'playing', 'seeked', 'timeupdate', 'pause']) el.removeEventListener(e, start)
    }
  }, [video, track])

  return (
    <div className="pl-subs" aria-hidden="true">
      {now.top && <SubtitleCue text={now.top} style={style} align="top" />}
      {now.bottom && <SubtitleCue text={now.bottom} style={style} />}
    </div>
  )
}
