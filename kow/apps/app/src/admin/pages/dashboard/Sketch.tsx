import type { ReactNode } from 'react'
import { widgetDef, type Sketch, type WidgetId, type WidgetSize } from './catalog'
import { spanOf } from './layout'

/** A cell of the sketched grid, and the gap between two, in units of the drawing. */
const CELL = 44
const GAP = 6
const PAD = 8
const across = (cells: number) => cells * CELL + (cells - 1) * GAP

const HEIGHTS = [0.45, 0.7, 0.35, 0.85, 0.6, 1, 0.5, 0.75, 0.4, 0.9, 0.65, 0.55]

/** A drawing of a widget at one of its sizes: the cells it takes on a grid of `columns`, and the kind of content in them. */
export function SketchOf({ id, size, columns = 4 }: { id: WidgetId; size: WidgetSize; columns?: number }) {
  const span = spanOf({ id, size }, columns)
  const w = across(span.w)
  const h = across(span.h)
  const { sketch } = widgetDef(id)
  const figure = size === 'small'
  return (
    <svg className="dash-sketch" viewBox={`0 0 ${w} ${h}`} width={w} height={h} aria-hidden="true">
      <rect className="dash-sketch-box" width={w} height={h} rx="7" />
      <rect className="dash-sketch-text" x={PAD} y={PAD} width={Math.min(w - 2 * PAD, 34) * (figure ? 0.65 : 1)} height="4" rx="2" />
      {figure
        ? <><rect className="dash-sketch-mark" x={PAD} y={h - 22} width="18" height="8" rx="2" /><rect className="dash-sketch-text" x={PAD} y={h - 10} width="26" height="3" rx="1.5" /></>
        : <Content kind={sketch} w={w - 2 * PAD} h={h - 2 * PAD - 9} />}
    </svg>
  )
}

function Content({ kind, w, h }: { kind: Sketch; w: number; h: number }): ReactNode {
  const rows = Math.max(2, Math.floor(h / 10))
  const inner = (() => {
    switch (kind) {
      case 'columns': {
        const n = w > 150 ? 12 : 8
        const step = w / n
        return Array.from({ length: n }, (_, i) => {
          const bar = HEIGHTS[i]! * h
          return <rect key={i} className="dash-sketch-mark" x={i * step + step * 0.15} y={h - bar} width={step * 0.7} height={bar} rx="1.5" />
        })
      }
      case 'line':
        return <polyline className="dash-sketch-line" points={HEIGHTS.slice(0, 8).map((v, i) => `${(i * w) / 7},${h - v * h * 0.9}`).join(' ')} />
      case 'bars':
        return Array.from({ length: rows }, (_, i) => <rect key={i} className="dash-sketch-mark" y={(i * h) / rows} width={w * (1 - (i * 0.75) / rows)} height="5" rx="2.5" />)
      case 'cards': {
        const n = w > 170 ? 3 : w > 120 ? 2 : 1
        const down = h > 50 ? (w < 60 ? 3 : 2) : 1
        const cw = (w - (n - 1) * 4) / n
        const ch = (h - (down - 1) * 4) / down
        return Array.from({ length: n * down }, (_, i) => (
          <g key={i} transform={`translate(${(i % n) * (cw + 4)} ${Math.floor(i / n) * (ch + 4)})`}>
            <rect className="dash-sketch-card" width={cw} height={ch} rx="3" />
            <rect className="dash-sketch-mark" x="4" y={ch - 6} width={cw * 0.5} height="2.5" rx="1.25" />
          </g>
        ))
      }
      case 'rows':
      case 'figure':
        return Array.from({ length: rows }, (_, i) => (
          <g key={i} transform={`translate(0 ${(i * h) / rows})`}>
            <rect className="dash-sketch-text" width={w * (0.4 + HEIGHTS[i % 12]! * 0.25)} height="4" rx="2" />
            <rect className="dash-sketch-mark" x={w - 12} width="12" height="4" rx="2" />
          </g>
        ))
    }
  })()
  return <g transform={`translate(${PAD} ${PAD + 9})`}>{inner}</g>
}

/** A size as filled cells of a small grid, four across and two down. It is drawn beside the measure, or in a button that
    has a name. */
export function SizeCells({ id, size }: { id: WidgetId; size: WidgetSize }) {
  const { w, h } = spanOf({ id, size }, 4)
  return (
    <svg className="dash-size-cells" viewBox="0 0 20 20" width="20" height="20" aria-hidden="true">
      {Array.from({ length: 8 }, (_, i) => {
        const x = i % 4
        const y = Math.floor(i / 4)
        return <rect key={i} x={0.75 + x * 4.75} y={5.75 + y * 4.75} width="4.25" height="4.25" rx="1" data-on={(x < w && y < h) || undefined} />
      })}
    </svg>
  )
}
