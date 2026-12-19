import type { ChartColor } from './chartColors'
import './Charts.css'

/** The track and the fill of a thin bar. Decoration: its owner says the value in words. `track` shows the unfilled part,
    for a share of a whole; a bar in a ranking has none, because its longest bar is not "full". */
export function Bar({ share, color = 'accent', track = true }: { share: number; color?: ChartColor; track?: boolean }) {
  return (
    <span className="chart-bar-track" data-c={color} data-bare={track ? undefined : ''} aria-hidden="true">
      <span className="chart-bar-fill" style={{ inlineSize: `${Number((Math.min(1, Math.max(0, share)) * 100).toFixed(1))}%` }} />
    </span>
  )
}

/** A part of a whole that changes while a person looks at it (tasks that run against their limit, space in use): a thin
    bar. `text` is the value in words ("3 of 4"), for screen readers; write it beside the meter too. For work that has an
    end, use `ProgressBar`. */
export function Meter({ label, value, max, text, color }: { label: string; value: number; max: number; text: string; color?: ChartColor }) {
  return (
    <span className="chart-meter" role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={max} aria-valuenow={Math.min(value, max)} aria-valuetext={text}>
      <Bar share={max > 0 ? value / max : 0} color={color} />
    </span>
  )
}
