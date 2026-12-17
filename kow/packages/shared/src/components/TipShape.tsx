import { useId, useLayoutEffect, useRef, useState } from 'react'
import './TipShape.css'

/** Room around the box for the arrow and the shadow. */
const PAD = 32
/** The corner radius of the box (the `tip` role's `--radius-item`). */
const RADIUS = 8

/** The outline of a box `w` by `h` at (PAD, PAD) with round corners and an arrow on one side. `x` is the arrow's
    middle, from the box's left edge; `size` is the arrow's height. */
function silhouette(w: number, h: number, side: 'above' | 'below', x: number, size: number) {
  const r = Math.min(RADIUS, w / 2, h / 2)
  const half = size * 1.25
  const ax = Math.min(Math.max(x, r + half), w - r - half) + PAD
  const [L, T, R, B] = [PAD, PAD, PAD + w, PAD + h]
  // Clockwise from the top left corner. The arrow is on the top edge when the box is below what it points at.
  const top = side === 'below' ? `L${ax - half},${T} L${ax},${T - size} L${ax + half},${T} ` : ''
  const bottom = side === 'above' ? `L${ax + half},${B} L${ax},${B + size} L${ax - half},${B} ` : ''
  return `M${L + r},${T} ${top}L${R - r},${T} Q${R},${T} ${R},${T + r} L${R},${B - r} Q${R},${B} ${R - r},${B} ${bottom}L${L + r},${B} Q${L},${B} ${L},${B - r} L${L},${T + r} Q${L},${T} ${L + r},${T} Z`
}

/** The `tip` material drawn as one shape with an arrow, behind the content of a tip or a card. The glass is one
    clipped layer, so its blur runs under the arrow too; a drawn line outlines the whole silhouette (no seam where the
    arrow meets the box), lit at the top like the other glass, and the shadow follows the arrow. Put it first in a box
    that is positioned and has `isolation: isolate`. `side` is "below" when the box sits under what it points at (the
    arrow points up), "above" for the reverse; `arrow` is the arrow's middle, from the box's left edge. */
export function TipShape({ side, arrow, size = 6 }: { side: 'above' | 'below'; arrow: number; size?: number }) {
  const ref = useRef<HTMLSpanElement>(null)
  const [box, setBox] = useState<{ w: number; h: number }>()
  const id = useId().replace(/[^\w-]/g, '')
  useLayoutEffect(() => {
    const el = ref.current!
    const measure = () => setBox((old) => {
      const w = el.offsetWidth - PAD * 2
      const h = el.offsetHeight - PAD * 2
      return old?.w === w && old.h === h ? old : { w, h }
    })
    measure()
    const watcher = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(measure)
    watcher?.observe(el)
    return () => watcher?.disconnect()
  }, [])
  const d = box && box.w > 0 && box.h > 0 ? silhouette(box.w, box.h, side, arrow, size) : undefined
  return (
    <span ref={ref} className="tip-shape" aria-hidden="true">
      <span className="tip-glass" data-material="tip" style={{ clipPath: d ? `path('${d}')` : 'inset(100%)' }} />
      {d && (
        <svg className="tip-line">
          <defs>
            <linearGradient id={`${id}l`} x1="0" y1="0" x2="0" y2="1">
              <stop offset="0" style={{ stopColor: 'var(--mat-tip-edge)' }} />
              <stop offset="0.5" style={{ stopColor: 'var(--mat-tip-line)' }} />
            </linearGradient>
            <filter id={`${id}s`} x="-50%" y="-50%" width="200%" height="200%"><feDropShadow dx="0" dy="8" stdDeviation="10" style={{ floodColor: 'color-mix(in srgb, var(--ground) 55%, transparent)' }} /></filter>
            <mask id={`${id}m`}><rect width="100%" height="100%" fill="#fff" /><path d={d} fill="#000" /></mask>
          </defs>
          {/* The shadow, cut away inside the shape so it never darkens the glass. */}
          <path d={d} fill="#000" filter={`url(#${id}s)`} mask={`url(#${id}m)`} />
          <path d={d} fill="none" stroke={`url(#${id}l)`} strokeWidth="1" />
        </svg>
      )}
    </span>
  )
}
