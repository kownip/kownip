import { useState } from 'react'
import { useCountdown } from '@kow/shared'
import type { NextUp } from './upNext'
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
      <p>Next episode in {secs} s: <b>{next.title}</b></p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={() => answer(onPlay)}>Play now</button>
        <button type="button" className="btn" onClick={() => answer(onCancel)}>Cancel</button>
      </div>
    </div>
  )
}
