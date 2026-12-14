import { useRef, type ReactNode } from 'react'
import { ChartFrame, ChartTip, Plot, pointerIn, tipText, usePlotFocus, usePlotSize, type ChartSeries, type TipRow } from './ChartFrame'
import { columnPath, labelStep, niceTicks } from './chartScale'

/** One column: its short label under the axis, its full name in the tooltip and the table, a value per series, and
    lines that only the tooltip and the table show (figures in another unit). */
export interface Column { key: string; label: string; long: string; values: number[]; extra?: TipRow[] }

/* The drawing's margins, in pixels: room for the value labels at the left and the category labels under the axis. */
const TOP = 10
const BOTTOM = 22
const RIGHT = 4
/** The widest a column gets: a thin mark, the rest of its slot is air. */
const MAX_BAR = 24
/** The gap between two stacked parts of a column. */
const SEG_GAP = 2

/** Columns over time, stacked when there are two series. Each column grows from one baseline, square there and rounded at
    its top. `format` writes a value in words (tooltip, table); `tick` writes the axis labels, from `ticks` (round
    values up to the largest column). */
export function ColumnChart({ label, category, series, columns, format, tick = format, ticks = niceTicks, empty, controls }: {
  label: string
  /** One category in the singular, capitalised: "Day", "Week". The table's first header; lower-cased for the keys hint. */
  category: string
  series: ChartSeries[]
  columns: Column[]
  format: (value: number) => string
  tick?: (value: number) => string
  ticks?: (max: number) => number[]
  /** Said in place of the drawing when every value is 0. */
  empty: string
  controls?: ReactNode
}) {
  const box = useRef<HTMLDivElement>(null)
  const { width, height } = usePlotSize(box)
  const focus = usePlotFocus(columns.length)
  const totals = columns.map((c) => c.values.reduce((a, b) => a + b, 0))
  const stacked = series.length > 1
  const axis = ticks(Math.max(0, ...totals))
  const top = axis.at(-1) || 1
  const tickLabels = axis.map(tick)
  const left = Math.max(28, Math.max(...tickLabels.map((t) => t.length)) * 6.5 + 10)
  const plotW = Math.max(1, width - left - RIGHT)
  const plotH = Math.max(1, height - TOP - BOTTOM)
  const band = plotW / Math.max(1, columns.length)
  const barW = Math.max(1, Math.min(MAX_BAR, band - Math.max(1, Math.min(SEG_GAP * 3, band * 0.3))))
  const y = (v: number) => TOP + plotH - (v / top) * plotH
  const step = labelStep(columns.length, plotW)

  const tipRows = (c: Column, total: number): TipRow[] => [
    ...series.map((s, i) => ({ name: s.name, value: format(c.values[i] ?? 0), color: s.color })),
    ...(stacked ? [{ name: 'Total', value: format(total) }] : []),
    ...(c.extra ?? []),
  ]
  const active = focus.active === undefined ? undefined : columns[focus.active]
  const activeRows = active ? tipRows(active, totals[focus.active ?? 0] ?? 0) : []

  // The lines only the tooltip shows become columns of the table, in the order they first appear.
  const extras = [...new Set(columns.flatMap((c) => (c.extra ?? []).map((e) => e.name)))]
  const table = {
    head: [category, ...series.map((s) => s.name), ...(stacked ? ['Total'] : []), ...extras],
    rows: columns.map((c, i) => ({
      key: c.key,
      cells: [
        c.long,
        ...series.map((_, s) => format(c.values[s] ?? 0)),
        ...(stacked ? [format(totals[i] ?? 0)] : []),
        ...extras.map((name) => c.extra?.find((e) => e.name === name)?.value ?? '—'),
      ],
    })),
  }
  const nothing = totals.every((t) => t === 0)

  return (
    <ChartFrame label={label} series={series} controls={controls} table={table} empty={nothing ? empty : undefined}>
      <Plot
        label={label}
        category={category.toLowerCase()}
        box={box}
        focus={focus}
        live={active ? tipText(active.long, activeRows) : undefined}
        onPointer={(e) => {
          const { x } = pointerIn(e)
          return x < left ? undefined : Math.floor((x - left) / band)
        }}
      >
        <svg width={width} height={height} aria-hidden="true">
          {axis.map((t, i) => (
            <g key={t}>
              <line className={i === 0 ? 'chart-base' : 'chart-grid'} x1={left} x2={width - RIGHT} y1={y(t)} y2={y(t)} />
              <text className="chart-tick" x={left - 8} y={y(t)} dy="0.32em" textAnchor="end">{tickLabels[i]}</text>
            </g>
          ))}
          {focus.active !== undefined && <rect className="chart-band" x={left + focus.active * band} y={TOP} width={band} height={plotH} />}
          {columns.map((c, i) => {
            const x = left + i * band + (band - barW) / 2
            let base = 0
            const parts = series.map((s, si) => {
              const v = c.values[si] ?? 0
              const from = base
              base += v
              return { s, v, from, to: base }
            }).filter((p) => p.v > 0)
            return (
              <g key={c.key} className={focus.active === i ? 'chart-col is-active' : 'chart-col'}>
                {parts.map((p, pi) => {
                  const last = pi === parts.length - 1
                  const y0 = y(p.from) - (pi > 0 ? SEG_GAP / 2 : 0)
                  const y1 = y(p.to) + (last ? 0 : SEG_GAP / 2)
                  const h = Math.max(last ? 1 : 0, y0 - y1)
                  return last
                    ? <path key={p.s.id} data-c={p.s.color} d={columnPath(x, y0 - h, barW, h)} />
                    : <rect key={p.s.id} data-c={p.s.color} x={x} y={y1} width={barW} height={h} />
                })}
              </g>
            )
          })}
          {columns.map((c, i) => {
            if (i % step !== 0) return null
            const cx = left + i * band + band / 2
            const half = c.label.length * 3.2
            return <text key={c.key} className="chart-tick" x={Math.min(width - RIGHT - half, Math.max(left + half, cx))} y={height - 6} textAnchor="middle">{c.label}</text>
          })}
        </svg>
        {active && focus.active !== undefined && (
          <ChartTip x={left + focus.active * band + band / 2} width={width} title={active.long} rows={activeRows} />
        )}
      </Plot>
    </ChartFrame>
  )
}
