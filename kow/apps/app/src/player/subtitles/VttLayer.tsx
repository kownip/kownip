import type { RefObject } from 'react'
import { useSubtitleStyle } from '@kow/shared'
import type { SubtitleSegments } from './feed'
import { parseVtt } from './vtt'
import { useFeedTrack, ViewerCues, type CueReader } from './ViewerCues'

/** Reads WebVTT segments. A cue seen before (same start, end and text) is skipped. */
export function vttReader(): CueReader {
  const seen = new Set<string>()
  return {
    read: (text) => {
      const cues = parseVtt(text)
      const fresh = cues.filter((c) => {
        const key = `${c.start}|${c.end}|${c.text}`
        return !seen.has(key) && !!seen.add(key)
      })
      return { fresh, total: cues.length }
    },
  }
}

interface VttLayerProps {
  video: RefObject<HTMLVideoElement | null>
  /** The WebVTT track's segments, absolute. */
  segments: SubtitleSegments
  /** The subtitles could not be loaded, or they hold no cue (see the feed's empty rule). */
  onFail: () => void
}

/** A WebVTT track drawn in the viewer's saved subtitle design. */
export function VttLayer({ video, segments, onFail }: VttLayerProps) {
  const { style } = useSubtitleStyle()
  const track = useFeedTrack(video, segments, vttReader, onFail)
  return <ViewerCues video={video} track={track} style={style} />
}
