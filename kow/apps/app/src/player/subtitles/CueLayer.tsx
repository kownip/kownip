import type { RefObject } from 'react'
import type { SubtitleStyle } from '@kow/shared'
import { dialogueLines, parseAssHeader, parseDialogue, type AssHeader } from './ass'
import type { SubtitleSegments } from './feed'
import { useFeedTrack, ViewerCues, type CueReader } from './ViewerCues'

interface CueLayerProps {
  video: RefObject<HTMLVideoElement | null>
  /** The ASS track's segments, absolute. */
  segments: SubtitleSegments
  style: SubtitleStyle
  /** The subtitles could not be loaded, or they hold no cue (see the feed's empty rule). */
  onFail: () => void
}

/** Reads ASS segments against the script header. A `Dialogue:` line seen before is skipped: the whole line holds its start,
    end and text. */
export function assReader(): CueReader {
  let header: AssHeader = { styles: new Map(), eventCols: [] }
  const seen = new Set<string>()
  return {
    header: (text) => { header = parseAssHeader(text) },
    read: (text) => {
      const lines = dialogueLines(text)
      const fresh = lines.filter((line) => !seen.has(line) && !!seen.add(line))
      return { fresh: parseDialogue(header, fresh), total: lines.length }
    },
  }
}

/** The viewer's own look for an ASS track: its words, timing and emphasis, drawn with the saved subtitle design. */
export default function CueLayer({ video, segments, style, onFail }: CueLayerProps) {
  const track = useFeedTrack(video, segments, assReader, onFail)
  return <ViewerCues video={video} track={track} style={style} />
}
