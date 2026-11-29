import { useEffect, type RefObject } from 'react'
import type { SubtitleSegments } from './feed'
import { VttLayer } from './VttLayer'

interface ManifestSubtitlesProps {
  video: RefObject<HTMLVideoElement | null>
  /** The WebVTT track's segments, absolute; absent while no WebVTT subtitle is on. */
  segments?: SubtitleSegments
  wireless?: boolean
  /** The subtitles could not be loaded, or they hold no cue. */
  onFail: () => void
}

/** Keeps the stream's own subtitle tracks off while kow draws the subtitles, and draws a WebVTT track in the viewer's saved
    style. */
export function ManifestSubtitles({ video, segments, wireless = false, onFail }: ManifestSubtitlesProps) {
  useEffect(() => {
    const el = video.current
    // On an AirPlay screen and in Safari's own full-screen player the stream's subtitle track shows instead (see
    // `useStreamSubtitles`); leave the tracks alone.
    if (!el || wireless) return
    const tracks = el.textTracks
    const disableAll = () => {
      for (const track of Array.from(tracks)) track.mode = 'disabled'
    }
    tracks.addEventListener('addtrack', disableAll)
    disableAll()
    return () => tracks.removeEventListener('addtrack', disableAll)
  }, [video, wireless])
  if (!segments || wireless) return null
  return <VttLayer video={video} segments={segments} onFail={onFail} />
}
