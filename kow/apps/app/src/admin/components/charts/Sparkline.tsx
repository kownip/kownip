import type { ChartColor } from './chartColors'
import './Charts.css'

/** The shape of a figure over time, beside that figure: a thin line over a faint wash, from 0 to its highest value. It has no
    axis, no tooltip and no table, so it is decoration: the figure is in words, and a chart on the page has the numbers.
    `title` says which time it covers. Nothing is drawn when every value is 0. */
export function Sparkline({ values, title, color = 'accent' }: { values: readonly number[]; title: string; color?: ChartColor }) {
  const max = Math.max(0, ...values)
  if (values.length < 2 || max === 0) return null
  const line = values.map((v, i) => `${i === 0 ? 'M' : 'L'}${((i / (values.length - 1)) * 100).toFixed(2)},${(100 - (v / max) * 100).toFixed(2)}`).join('')
  return (
    <span className="chart-spark" data-c={color} title={title} aria-hidden="true">
      <svg viewBox="0 0 100 100" preserveAspectRatio="none">
        <path className="chart-spark-wash" d={`${line}V100H0Z`} />
        <path className="chart-spark-line" d={line} />
      </svg>
    </span>
  )
}
