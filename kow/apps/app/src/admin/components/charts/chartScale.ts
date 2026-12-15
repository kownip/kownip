/* The arithmetic the charts share: a value axis with round ticks, and which category labels fit along the bottom. */

/** Round tick values from 0 up to at least `max`: steps of 1, 2 or 5 times a power of ten, about `count` of them. The
    last tick is the top of the axis. With `max` 0 the axis is 0 to 1, so a flat chart still has a scale. */
export function niceTicks(max: number, count = 4): number[] {
  if (!(max > 0)) return [0, 1]
  const raw = max / count
  const power = 10 ** Math.floor(Math.log10(raw))
  const step = [1, 2, 5, 10].map((m) => m * power).find((s) => s >= raw) ?? 10 * power
  const ticks: number[] = []
  for (let v = 0; v < max + step / 2; v += step) ticks.push(v)
  if ((ticks.at(-1) ?? 0) < max) ticks.push(ticks.length * step)
  return ticks
}

/** Round ticks for a duration in milliseconds, on whole hours (or whole minutes under two hours). */
export function durationTicks(maxMs: number, count = 4): number[] {
  const unit = maxMs >= 2 * 3_600_000 ? 3_600_000 : 60_000
  return niceTicks(maxMs / unit, count).map((t) => t * unit)
}

/** Which of `n` categories get a label along an axis `width` pixels wide, so the labels do not touch: every `step`th,
    counted from the first. */
export function labelStep(n: number, width: number, minGap = 72): number {
  if (n <= 1) return 1
  const fits = Math.max(2, Math.floor(width / minGap))
  return Math.max(1, Math.ceil(n / fits))
}

/** A column's outline: square at the baseline, its top corners rounded by up to `radius`. */
export function columnPath(x: number, y: number, w: number, h: number, radius = 4): string {
  if (h <= 0 || w <= 0) return ''
  const r = Math.min(radius, w / 2, h)
  return `M${x},${y + h}V${y + r}Q${x},${y} ${x + r},${y}H${x + w - r}Q${x + w},${y} ${x + w},${y + r}V${y + h}Z`
}
