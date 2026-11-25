import { useEffect, useState } from 'react'
import type { NextUp } from './upNext'
import '../lounge/PlayerLounge.css' // the prompt sheet (`pl-prompt`), shared with the room's prompts

/** The countdown before the next episode starts by itself, in seconds. Same as in a Lounge Room. */
export const UP_NEXT_SECS = 10

/** Shown when an episode ends outside a Lounge Room: the next one starts after the countdown, or at once on Play now. */
export function UpNextPrompt({ next, onPlay, onCancel }: { next: NextUp; onPlay: () => void; onCancel: () => void }) {
  const [secs, setSecs] = useState(UP_NEXT_SECS)
  useEffect(() => {
    const t = window.setInterval(() => setSecs((s) => s - 1), 1000)
    return () => window.clearInterval(t)
  }, [])
  useEffect(() => { if (secs <= 0) onPlay() }, [secs]) // eslint-disable-line react-hooks/exhaustive-deps -- fire once, at zero
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Up next">
      <p>Next episode in {Math.max(0, secs)} s: <b>{next.title}</b></p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={onPlay}>Play now</button>
        <button type="button" className="btn" onClick={onCancel}>Cancel</button>
      </div>
    </div>
  )
}
