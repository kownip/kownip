import { lazy, Suspense, useState, type RefObject } from 'react'
import { useSubtitleStyle } from '@kow/shared'
import CueLayer from './CueLayer'
import type { SubtitleSegments } from './feed'

// libass and its WebAssembly are a few megabytes: they load only when a file is drawn in its own look.
const AssLayer = lazy(() => import('./AssLayer'))

interface SubtitlesProps {
  video: RefObject<HTMLVideoElement | null>
  /** The ASS track's segments, absolute. */
  segments: SubtitleSegments
  /** Told when the file's own look could not be drawn and the viewer's style stands in. */
  onFallback: () => void
  /** Told when the subtitles did not load or hold no cue. */
  onFail: () => void
}

/** The subtitle layer for an ASS track. The viewer's "Override embedded styling" choice picks the renderer: on (the default)
    draws the words in their saved design, off lets libass draw the file as its author made it. */
export function Subtitles({ video, segments, onFallback, onFail }: SubtitlesProps) {
  const { style } = useSubtitleStyle()
  const [libassFailed, setLibassFailed] = useState(false)
  if (style.overrideEmbedded || libassFailed) return <CueLayer video={video} segments={segments} style={style} onFail={onFail} />
  return (
    <Suspense fallback={null}>
      <AssLayer video={video} segments={segments} onFail={() => { setLibassFailed(true); onFallback() }} onMissing={onFail} />
    </Suspense>
  )
}
