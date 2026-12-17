import './Sparkline.css'

const W = 120
const H = 28
/** Room for the stroke at the top and the bottom. */
const PAD = 2
/** The longest series drawn as it is. A longer one is averaged down, so a second-by-second history stays a calm line. */
const MAX_POINTS = 60

/** Averages `values` into at most `MAX_POINTS` buckets. */
function shrink(values: number[]): number[] {
  if (values.length <= MAX_POINTS) return values
  const size = Math.ceil(values.length / MAX_POINTS)
  const out: number[] = []
  for (let i = 0; i < values.length; i += size) {
    const part = values.slice(i, i + size)
    out.push(part.reduce((sum, v) => sum + v, 0) / part.length)
  }
  return out
}

/** A line with no axes: the shape of a series over time, oldest first, for a number that sits beside it. `label` is what
    a screen reader hears in its place (the number and what it is). The line has no motion, so reduced motion changes
    nothing here. */
export function Sparkline({ values, label }: { values: number[]; label: string }) {
  const points = shrink(values)
  const top = Math.max(1, ...points)
  const x = (i: number) => (points.length > 1 ? (i / (points.length - 1)) * W : W)
  const y = (v: number) => H - PAD - (v / top) * (H - 2 * PAD)
  const line = points.map((v, i) => `${i === 0 ? 'M' : 'L'}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join('')
  const flat = points.every((v) => v === 0)
  return (
    <svg className="sparkline" viewBox={`0 0 ${W} ${H}`} role="img" aria-label={label} data-flat={flat ? '' : undefined}>
      {points.length > 1 && !flat && <path className="sparkline-area" d={`${line}L${W},${H - PAD}L0,${H - PAD}Z`} />}
      <path className="sparkline-line" d={points.length > 1 ? line : `M0,${H - PAD}L${W},${H - PAD}`} />
    </svg>
  )
}
