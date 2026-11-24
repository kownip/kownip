import { useEffect, useState, type RefObject } from 'react'
import { SubtitleCue, useSubtitleStyle } from '@kow/shared'

/** Preserve the emphasis supported by SubtitleCue, while discarding WebVTT positioning and voice markup. */
function cueText(cue: TextTrackCue): string {
  if (!('getCueAsHTML' in cue)) return ''
  const fragment = (cue as VTTCue).getCueAsHTML()
  const text = (node: Node): string => {
    if (node.nodeType === Node.TEXT_NODE) return node.textContent ?? ''
    const children = Array.from(node.childNodes, text).join('')
    const tag = node.nodeName.toLowerCase()
    return ['i', 'b', 'u'].includes(tag) ? `<${tag}>${children}</${tag}>` : children
  }
  return text(fragment)
}

/** Draw a WebVTT document using the viewer's saved style. */
export function ManifestSubtitles({ video, url, wireless = false }: { video: RefObject<HTMLVideoElement | null>; url?: string; wireless?: boolean }) {
  const { style } = useSubtitleStyle()
  const [text, setText] = useState('')
  useEffect(() => {
    const el = video.current
    // On an AirPlay screen and in Safari's own full-screen player the stream's subtitle track shows instead (see
    // `useStreamSubtitles`); leave the tracks alone.
    if (!el || wireless) return
    const tracks = el.textTracks
    let selected: TextTrack | undefined
    const read = () => setText(Array.from(selected?.activeCues ?? [], cueText).filter(Boolean).join('\n'))
    const disableOthers = () => {
      for (const track of Array.from(tracks)) if (track !== selected) track.mode = 'disabled'
    }
    tracks.addEventListener('addtrack', disableOthers)
    let element: HTMLTrackElement | undefined
    if (url) {
      element = document.createElement('track')
      element.kind = 'subtitles'
      element.src = url
      el.appendChild(element)
      selected = element.track
      selected.mode = 'hidden'
      selected.addEventListener('cuechange', read)
    }
    disableOthers()
    return () => {
      tracks.removeEventListener('addtrack', disableOthers)
      selected?.removeEventListener('cuechange', read)
      if (selected) selected.mode = 'disabled'
      element?.remove()
      setText('')
    }
  }, [video, url, wireless])
  return <div className="pl-subs" aria-hidden="true">{text && <SubtitleCue text={text} style={style} />}</div>
}
