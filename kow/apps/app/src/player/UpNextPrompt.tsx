import { useState, type PointerEvent as ReactPointerEvent } from 'react'
import { CloseIcon, NextEpisodeIcon, useCountdown } from '@kow/shared'
import { episodeLabel, type EpisodeTarget, type NextUp, type SkippedEpisode } from './upNext'
import { EpisodeHoverCard } from './host/controls'
import '../lounge/PlayerLounge.css' // the prompt sheet (`pl-prompt`) and up-next pill (`pl-upnext`), shared with the room's prompts

/** The countdown before the next episode starts by itself, in seconds. Same as in a Lounge Room. */
export const UP_NEXT_SECS = 10

/** Bottom-right countdown-fill pill shared by solo playback and Lounge rooms. Hovering reveals the target episode card. */
export function UpNextPill({ secs, totalSecs = UP_NEXT_SECS, target, title, note, disabled, onPlay, onCancel }: {
  secs: number
  totalSecs?: number
  target?: EpisodeTarget
  title?: string
  note?: string
  disabled?: string | false
  onPlay: () => void
  onCancel: () => void
}) {
  const [hover, setHover] = useState(false)
  const fill = totalSecs > 0 ? Math.max(0, Math.min(1, (totalSecs - secs) / totalSecs)) : 1
  const hoverTitle = target?.title ?? title
  const onEnter = (e: ReactPointerEvent<HTMLSpanElement>) => {
    if (e.pointerType !== 'touch' && hoverTitle) setHover(true)
  }
  return (
    <div className="pl-upnext" role="alertdialog" aria-label="Up next">
      {note && <p className="kow-glass kow-glass--toast pl-upnext-note" data-material="toast">{note}</p>}
      <div className="pl-upnext-row">
        <button type="button" className="kow-glass kow-glass--control pl-btn pl-upnext-cancel" data-material="control"
          aria-label="Cancel" title={disabled || 'Cancel'} disabled={!!disabled} onClick={onCancel}>
          <CloseIcon />
        </button>
        <span className="pl-ep-wrap" onPointerEnter={onEnter} onPointerLeave={() => setHover(false)}>
          <button type="button" className="kow-glass kow-glass--control pl-btn pl-text pl-upnext-pill" data-material="control"
            aria-label="Play now" title={disabled || (hover ? undefined : hoverTitle) || undefined} disabled={!!disabled}
            onClick={() => { setHover(false); onPlay() }}>
            <span className="pl-upnext-fill" aria-hidden="true" style={{ transform: `scaleX(${fill})` }} />
            <span className="pl-upnext-content">
              <NextEpisodeIcon />
              <span className="pl-upnext-label">Next episode</span>
              <span className="pl-upnext-secs">{secs} s</span>
            </span>
          </button>
          {hover && hoverTitle && (
            <EpisodeHoverCard placeLong={target?.placeLong ?? 'Up next'} title={hoverTitle} thumbUrl={target?.thumbUrl} />
          )}
        </span>
      </div>
    </div>
  )
}

/** Shown when an episode ends outside a Lounge Room: the next one starts after the countdown, or at once on Play now. */
export function UpNextPrompt({ next, target, onPlay, onCancel }: { next: NextUp; target?: EpisodeTarget; onPlay: () => void; onCancel: () => void }) {
  // The first answer counts, the countdown's or the person's: the prompt can stay a moment after it.
  const [answered, setAnswered] = useState(false)
  const answer = (act: () => void) => { if (!answered) { setAnswered(true); act() } }
  const secs = useCountdown(UP_NEXT_SECS, () => answer(onPlay), !answered)
  return (
    <UpNextPill secs={secs} target={target} title={next.title} note={next.note}
      onPlay={() => answer(onPlay)} onCancel={() => answer(onCancel)} />
  )
}

/** Shown when an episode ends, no later one has a file, and the library lists one that has none. There is nothing to start, so no countdown. */
export function MissingNextPrompt({ episode, onClose }: { episode: SkippedEpisode; onClose: () => void }) {
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Next episode">
      <p>The next episode, {episodeLabel(episode)}, is not in your library.</p>
      <div className="pl-prompt-row">
        <button type="button" className="btn" onClick={onClose}>Close</button>
      </div>
    </div>
  )
}
