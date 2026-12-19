import { useRef } from 'react'
import { ChartFrame, ChartTip, Plot, tipText, usePlotFocus } from './ChartFrame'

/** How many steps the cells use above an empty one: `--chart-scale-1` to `--chart-scale-5`. */
const LEVELS = 5

/** A grid of counts, a row per `rows` entry and a column per `columns` entry, `values` row by row. A cell is brighter
    the more it holds: one hue, up to the full accent, with the steps in a key under the grid. Only the columns
    in `marks` are labelled over the grid; every cell has its full name (`cellName`) in the tooltip and the table. With
    `compact` (a small box such as a widget) the grid takes the height of its box and the key is left out. */
export function Heatmap({ label, rows, columns, marks, values, cellName, format, valueName, empty, compact }: {
  label: string
  rows: string[]
  columns: string[]
  /** The column indexes labelled over the grid. */
  marks: number[]
  values: number[]
  cellName: (row: number, column: number) => string
  format: (value: number) => string
  /** What a value counts, for the tooltip: "Plays". */
  valueName: string
  empty: string
  compact?: boolean
}) {
  const box = useRef<HTMLDivElement>(null)
  const cols = columns.length
  const focus = usePlotFocus(rows.length * cols, cols)
  const max = Math.max(0, ...values)
  const level = (v: number) => (v <= 0 || max === 0 ? 0 : Math.max(1, Math.ceil((v / max) * LEVELS)))
  const active = focus.active
  const tipOf = (i: number) => ({ title: cellName(Math.floor(i / cols), i % cols), rows: [{ name: valueName, value: format(values[i] ?? 0) }] })
  const table = {
    head: ['', ...columns],
    rows: rows.map((r, ri) => ({ key: r, cells: [r, ...columns.map((_, ci) => format(values[ri * cols + ci] ?? 0))] })),
  }
  const tip = active === undefined ? undefined : tipOf(active)

  return (
    <ChartFrame label={label} table={table} empty={max === 0 ? empty : undefined} className="chart-heat" compact={compact}>
      <Plot
        label={label}
        category="hour"
        box={box}
        focus={focus}
        live={tip ? tipText(tip.title, tip.rows) : undefined}
        onPointer={(e) => {
          const i = e.target instanceof HTMLElement ? e.target.dataset.i : undefined
          return i === undefined ? undefined : Number(i)
        }}
      >
        <div
          className="chart-heat-grid"
          style={{ gridTemplateColumns: `auto repeat(${cols}, minmax(0, 1fr))`, gridTemplateRows: `auto repeat(${rows.length}, minmax(0, 1fr))` }}
          aria-hidden="true"
        >
          <span />
          {columns.map((c, ci) => <span key={c} className="chart-heat-col">{marks.includes(ci) ? c : ''}</span>)}
          {rows.map((r, ri) => (
            <div key={r} className="chart-heat-row">
              <span className="chart-heat-label">{r}</span>
              {columns.map((c, ci) => {
                const i = ri * cols + ci
                return (
                  <span key={c} className="chart-heat-cell" data-i={i} data-level={level(values[i] ?? 0)} data-active={active === i || undefined}>
                    {active === i && tip && <ChartTip side={ci >= cols / 2 ? 'left' : 'right'} title={tip.title} rows={tip.rows} />}
                  </span>
                )
              })}
            </div>
          ))}
        </div>
        {!compact && (
          <div className="chart-heat-key" aria-hidden="true">
            <span>Fewer</span>
            {Array.from({ length: LEVELS + 1 }, (_, l) => <i key={l} className="chart-heat-cell" data-level={l} />)}
            <span>More</span>
          </div>
        )}
      </Plot>
    </ChartFrame>
  )
}
