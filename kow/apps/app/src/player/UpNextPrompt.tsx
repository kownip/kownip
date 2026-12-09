import { useState } from 'react'
import { useCountdown } from '@kow/shared'
import { episodeLabel, type NextUp, type SkippedEpisode } from './upNext'
import '../lounge/PlayerLounge.css' // the prompt sheet (`pl-prompt`), shared with the room's prompts

/** The countdown before the next episode starts by itself, in seconds. Same as in a Lounge Room. */
export const UP_NEXT_SECS = 10

/** Shown when an episode ends outside a Lounge Room: the next one starts after the countdown, or at once on Play now. */
export function UpNextPrompt({ next, onPlay, onCancel }: { next: NextUp; onPlay: () => void; onCancel: () => void }) {
  // The first answer counts, the countdown's or the person's: the prompt can stay a moment after it.
  const [answered, setAnswered] = useState(false)
  const answer = (act: () => void) => { if (!answered) { setAnswered(true); act() } }
  const secs = useCountdown(UP_NEXT_SECS, () => answer(onPlay), !answered)
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Up next">
      {next.note && <p>{next.note}</p>}
      <p>Next episode in {secs} s: <b>{next.title}</b></p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={() => answer(onPlay)}>Play now</button>
        <button type="button" className="btn" onClick={() => answer(onCancel)}>Cancel</button>
      </div>
    </div>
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
