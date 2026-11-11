import { lazy, Suspense, useState, type RefObject } from 'react'
import { useSubtitleStyle } from '@kow/shared'
import CueLayer from './CueLayer'

// libass and its WebAssembly are a few megabytes: they load only when a file is drawn in its own look.
const AssLayer = lazy(() => import('./AssLayer'))

interface SubtitlesProps {
  video: RefObject<HTMLVideoElement | null>
  /** The `.ass` document, absolute. */
  url: string
  /** Told when the file's own look could not be drawn and the viewer's style stands in. */
  onFallback: () => void
  /** Told when nothing could be drawn. */
  onFail: () => void
}

/** The subtitle layer for an ASS track. The viewer's "Override embedded styling" choice picks the renderer: on (the default)
    draws the words in their saved design, off lets libass draw the file as its author made it. */
export function Subtitles({ video, url, onFallback, onFail }: SubtitlesProps) {
  const { style } = useSubtitleStyle()
  const [libassFailed, setLibassFailed] = useState(false)
  if (style.overrideEmbedded || libassFailed) return <CueLayer video={video} url={url} style={style} onFail={onFail} />
  return (
    <Suspense fallback={null}>
      <AssLayer video={video} url={url} onFail={() => { setLibassFailed(true); onFallback() }} />
    </Suspense>
  )
}
