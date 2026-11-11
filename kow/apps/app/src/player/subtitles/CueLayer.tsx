import { useEffect, useState, type RefObject } from 'react'
import { SubtitleCue, type SubtitleStyle } from '@kow/shared'
import { activeAt, parseAss, type AssTrack } from './ass'

interface CueLayerProps {
  video: RefObject<HTMLVideoElement | null>
  /** The `.ass` document, absolute. */
  url: string
  style: SubtitleStyle
  /** The document could not be fetched. */
  onFail: () => void
}

/** The last document read, so a layer that is rebuilt (the player changing mode) does not fetch it again. */
let last: { url: string; track: AssTrack } | undefined

/** The viewer's own look: the document's words, timing and emphasis, drawn with the saved subtitle design. */
export default function CueLayer({ video, url, style, onFail }: CueLayerProps) {
  const [loaded, setLoaded] = useState(last)
  const track = loaded?.url === url ? loaded.track : undefined
  const [now, setNow] = useState({ bottom: '', top: '' })

  useEffect(() => {
    if (last?.url === url) return
    const abort = new AbortController()
    fetch(url, { signal: abort.signal })
      .then((res) => { if (!res.ok) throw new Error(String(res.status)); return res.text() })
      .then((doc) => { last = { url, track: parseAss(doc) }; setLoaded(last) })
      .catch(() => { if (!abort.signal.aborted) onFail() })
    return () => abort.abort()
  }, [url]) // eslint-disable-line react-hooks/exhaustive-deps -- onFail only sets state

  // `timeupdate` is too coarse for cues (about four a second), so the clock is read every frame while the picture plays, and
  // on the events that move it while it does not.
  useEffect(() => {
    const el = video.current
    if (!el || !track) return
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
