/* A progress bar whose fill eases toward the target instead of jumping. The server reports a new
   value every few seconds; the painted width is animated with requestAnimationFrame using a
   time-based exponential approach, so the change looks continuous. The text and ARIA values stay
   true to the target: only the fill is smoothed, never the numbers. Key the component by job id
   from the caller so a new job starts at its own value. */

import { reducedMotion } from '@kow/shared'
import { useEffect, useRef, useState, type ReactNode } from 'react'
import './ProgressBar.css'

/** Time constant of the ease. Roughly 95% of a jump is covered after three of these. */
const TAU_MS = 1500
/** A tab that slept for minutes should not snap; cap one frame's step. */
const MAX_STEP_MS = 64

const clampPct = (value: number) => Math.min(100, Math.max(0, value))
const num = (n: number) => n.toLocaleString('en-GB')

export interface ProgressBarProps {
  done: number
  total: number
  label: string
  /** Text for the line above the track. Defaults to "done of total". */
  text?: ReactNode
  /** Decimal places in the percentage label. */
  decimals?: number
  /** Animate the sweep; false for a bar that is not attached to a running job. */
  running?: boolean
  /** `line` draws only the track, with no text line: a hairline for the lower edge of a header. */
  variant?: 'block' | 'line'
  /** The total is not known: a sweep crosses the track and the ARIA value is left out. `line` only. */
  indeterminate?: boolean
}

export function ProgressBar({
  done,
  total,
  label,
  text,
  decimals = 0,
  running = true,
  variant = 'block',
  indeterminate = false,
}: ProgressBarProps) {
  const line = variant === 'line'
  const pct = clampPct(total > 0 ? (done / total) * 100 : 0)
  const reduced = reducedMotion()
  // The first paint shows the true value: only a change after it eases.
  const [shown, setShown] = useState(pct)
  const shownRef = useRef(pct)

  useEffect(() => {
    // Reduced motion paints the true value; the text and ARIA were always true.
    if (reduced) return
    let frame = 0
    let last = 0
    let started = false
    const step = (now: number) => {
      // The first frame has no previous timestamp; treat it as one short frame so it moves.
      const dt = started ? Math.min(MAX_STEP_MS, Math.max(0, now - last)) : 16
      started = true
      last = now
      const diff = pct - shownRef.current
      if (Math.abs(diff) < 0.25) {
        shownRef.current = pct
        setShown(pct)
        return
      }
      shownRef.current += diff * (1 - Math.exp(-dt / TAU_MS))
      setShown(shownRef.current)
      frame = requestAnimationFrame(step)
    }
    frame = requestAnimationFrame(step)
    return () => cancelAnimationFrame(frame)
  }, [pct, reduced])

  return (
    <div className={line ? 'live-bar live-bar-line' : 'live-bar'}>
      {!line && (
        <div className="bar-l">
          {text ?? <span>{num(done)} of {num(total)}</span>}
          <span>{pct.toFixed(decimals)}%</span>
        </div>
      )}
      <div
        className="bar"
        role="progressbar"
        aria-label={label}
        aria-valuenow={indeterminate ? undefined : Math.round(pct)}
        aria-valuemin={0}
        aria-valuemax={100}
        data-running={running && !indeterminate ? '' : undefined}
        data-indeterminate={indeterminate ? '' : undefined}
      >
        <i style={indeterminate ? undefined : { width: `${reduced ? pct : shown}%` }} />
      </div>
    </div>
  )
}
