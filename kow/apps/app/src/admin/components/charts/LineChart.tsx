import { useRef, type ReactNode } from 'react'
import { ChartFrame, ChartTip, Plot, pointerIn, tipText, usePlotFocus, usePlotSize, type ChartSeries, type TipRow } from './ChartFrame'
import { labelStep, niceTicks } from './chartScale'

/** One point on the lines: its short label under the axis, its full name in the tooltip and the table, and a value
    per series. */
export interface LinePoint { key: string; label: string; long: string; values: number[] }

const TOP = 10
const BOTTOM = 22
/** Room at the right for the last point's dot. */
const RIGHT = 8

/** Lines over time, one per series (at most two), with a faint wash under a single line. A hairline follows the pointer
    to the nearest point, and the tooltip lists every series there. */
export function LineChart({ label, category, series, points, format, tick = format, ticks = niceTicks, empty, controls }: {
  label: string
  category: string
  series: ChartSeries[]
  points: LinePoint[]
  format: (value: number) => string
  tick?: (value: number) => string
  ticks?: (max: number) => number[]
  empty: string
  controls?: ReactNode
}) {
  const box = useRef<HTMLDivElement>(null)
  const { width, height } = usePlotSize(box)
  const focus = usePlotFocus(points.length)
  const max = Math.max(0, ...points.flatMap((p) => p.values))
  const axis = ticks(max)
  const top = axis.at(-1) || 1
  const tickLabels = axis.map(tick)
  const left = Math.max(28, Math.max(...tickLabels.map((t) => t.length)) * 6.5 + 10)
  const plotW = Math.max(1, width - left - RIGHT)
  const plotH = Math.max(1, height - TOP - BOTTOM)
  const gap = points.length > 1 ? plotW / (points.length - 1) : 0
  const x = (i: number) => (points.length > 1 ? left + i * gap : left + plotW / 2)
  const y = (v: number) => TOP + plotH - (v / top) * plotH
  const step = labelStep(points.length, plotW)

  const rowsOf = (p: LinePoint): TipRow[] => series.map((s, i) => ({ name: s.name, value: format(p.values[i] ?? 0), color: s.color }))
  const active = focus.active === undefined ? undefined : points[focus.active]
  const table = {
    head: [category, ...series.map((s) => s.name)],
    rows: points.map((p) => ({ key: p.key, cells: [p.long, ...series.map((_, i) => format(p.values[i] ?? 0))] })),
  }
  const nothing = points.every((p) => p.values.every((v) => v === 0))
  const lastIndex = points.length - 1

  return (
    <ChartFrame label={label} series={series} controls={controls} table={table} empty={nothing ? empty : undefined}>
      <Plot
        label={label}
        category={category.toLowerCase()}
        box={box}
        focus={focus}
        live={active ? tipText(active.long, rowsOf(active)) : undefined}
        onPointer={(e) => {
          const px = pointerIn(e).x
          if (points.length === 0 || px < left - gap / 2) return undefined
          return points.length > 1 ? Math.round((px - left) / gap) : 0
        }}
      >
        <svg width={width} height={height} aria-hidden="true">
          {axis.map((t, i) => (
            <g key={t}>
              <line className={i === 0 ? 'chart-base' : 'chart-grid'} x1={left} x2={width - RIGHT} y1={y(t)} y2={y(t)} />
              <text className="chart-tick" x={left - 8} y={y(t)} dy="0.32em" textAnchor="end">{tickLabels[i]}</text>
            </g>
          ))}
          {active && <line className="chart-cross" x1={x(focus.active ?? 0)} x2={x(focus.active ?? 0)} y1={TOP} y2={TOP + plotH} />}
          {series.map((s, si) => {
            const line = points.map((p, i) => `${i === 0 ? 'M' : 'L'}${x(i)},${y(p.values[si] ?? 0)}`).join('')
            return (
              <g key={s.id} data-c={s.color}>
                {series.length === 1 && points.length > 1 && (
                  <path className="chart-area" d={`${line}L${x(lastIndex)},${y(0)}L${x(0)},${y(0)}Z`} />
                )}
                <path className="chart-line" d={line} />
                {[lastIndex, ...(focus.active !== undefined && focus.active !== lastIndex ? [focus.active] : [])].map((i) => {
                  const p = points[i]
                  return p ? <circle key={i} className="chart-dot" cx={x(i)} cy={y(p.values[si] ?? 0)} r={4} /> : null
                })}
              </g>
            )
          })}
          {points.map((p, i) => {
            if (i % step !== 0) return null
            const half = p.label.length * 3.2
            return <text key={p.key} className="chart-tick" x={Math.min(width - RIGHT - half, Math.max(left + half, x(i)))} y={height - 6} textAnchor="middle">{p.label}</text>
          })}
        </svg>
        {active && <ChartTip x={x(focus.active ?? 0)} width={width} title={active.long} rows={rowsOf(active)} />}
      </Plot>
    </ChartFrame>
  )
}
