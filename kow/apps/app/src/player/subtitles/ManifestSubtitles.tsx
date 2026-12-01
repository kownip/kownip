import { useEffect, type RefObject } from 'react'
import type { SubtitleSegments } from './feed'
import { VttLayer } from './VttLayer'

interface ManifestSubtitlesProps {
  video: RefObject<HTMLVideoElement | null>
  /** The WebVTT track's segments, absolute; absent while no WebVTT subtitle is on. */
  segments?: SubtitleSegments
  /** The page's subtitle layers are not on the screen (an AirPlay screen, Safari's own full-screen player): the stream's own
      track shows instead (see `useStreamSubtitles`), so leave the tracks alone. */
  away?: boolean
  /** The subtitles could not be loaded, or they hold no cue. */
  onFail: () => void
}

/** Keeps the stream's own subtitle tracks off while kow draws the subtitles, and draws a WebVTT track in the viewer's saved
    style. */
export function ManifestSubtitles({ video, segments, away = false, onFail }: ManifestSubtitlesProps) {
  useEffect(() => {
    const el = video.current
    if (!el || away) return
    const tracks = el.textTracks
    const disableAll = () => {
      for (const track of Array.from(tracks)) track.mode = 'disabled'
    }
    tracks.addEventListener('addtrack', disableAll)
    disableAll()
    return () => tracks.removeEventListener('addtrack', disableAll)
  }, [video, away])
  if (!segments || away) return null
  return <VttLayer video={video} segments={segments} onFail={onFail} />
}
