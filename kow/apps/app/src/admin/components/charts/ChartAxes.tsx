import type { ReactNode } from 'react'
import { CHAR_W, MARK, labelStep } from './chartScale'

/** Where the plot sits in its drawing, and the pixel of a value. */
export interface PlotArea { width: number; height: number; left: number; right: number; top: number; plotW: number; plotH: number; labelDrop: number; y: (value: number) => number }

/** The plot area of a chart with a value axis at the left and category labels under it: the axis is as wide as its
    longest label. `compact` leaves less air over and under it. `extraTop` adds room over the marks, for what is drawn above them. */
export function plotArea({ width, height, axis, labels, right, compact, extraTop = 0 }: { width: number; height: number; axis: number[]; labels: string[]; right: number; compact?: boolean; extraTop?: number }): PlotArea {
  const air = compact ? MARK.compact : MARK
  const top = air.top + extraTop
  const left = Math.max(...labels.map((t) => t.length)) * CHAR_W + MARK.axisGap
  const plotW = Math.max(1, width - left - right)
  const plotH = Math.max(1, height - top - air.bottom)
  const max = axis.at(-1) || 1
  return { width, height, left, right, top, plotW, plotH, labelDrop: air.labelDrop, y: (v) => top + plotH - (v / max) * plotH }
}

/** The grid: a hairline and a label per round value, the baseline a little stronger. */
export function ValueAxis({ area, axis, labels }: { area: PlotArea; axis: number[]; labels: string[] }) {
  return axis.map((t, i) => (
    <g key={t}>
      <line className={i === 0 ? 'chart-base' : 'chart-grid'} x1={area.left} x2={area.width - area.right} y1={area.y(t)} y2={area.y(t)} />
      <text className="chart-tick" x={area.left - MARK.axisGap / 2} y={area.y(t)} dy="0.32em" textAnchor="end">{labels[i]}</text>
    </g>
  ))
}

/** The labels under the plot, as many as fit without touching; the first and the last stay inside the drawing. */
export function CategoryAxis({ area, items, at }: { area: PlotArea; items: { key: string; label: string }[]; at: (index: number) => number }): ReactNode {
  const step = labelStep(items.length, area.plotW)
  return items.map((item, i) => {
    if (i % step !== 0) return null
    const half = (item.label.length * CHAR_W) / 2
    const x = Math.min(area.width - area.right - half, Math.max(area.left + half, at(i)))
    return <text key={item.key} className="chart-tick" x={x} y={area.height - area.labelDrop} textAnchor="middle">{item.label}</text>
  })
}
