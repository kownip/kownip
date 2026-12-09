import { useEffect, useRef, useState, type CSSProperties, type PointerEvent as ReactPointerEvent, type RefObject } from 'react'
import { clampBox, heightOf, sizeIndex, sizes, type Box } from '../mini'

/** Where the corner card sits and how big it is; remembered for the rest of the visit. `null` is the default corner. */
let remembered: Box | null = null

/** Dragging the card by its picture, and stepping it through its three sizes. A drag past a few pixels is not a click, so the
    picture's click (open the player page) checks `moved` first. */
export function useMiniBox(root: RefObject<HTMLDivElement | null>, on: boolean) {
  const [box, setBoxState] = useState<Box | null>(remembered)
  const moved = useRef(false)
  const setBox = (b: Box | null) => { remembered = b; setBoxState(b) }

  // The window shrinking can leave the card off screen or too big.
  useEffect(() => {
    if (!on) return
    const fit = () => setBoxState((b) => (b ? (remembered = clampBox(b, innerWidth, innerHeight)) : b))
    window.addEventListener('resize', fit)
    return () => window.removeEventListener('resize', fit)
  }, [on])

  const start = (e: ReactPointerEvent) => {
    if (e.button !== 0 || !root.current) return
    if ((e.target as HTMLElement).closest('button')) return
    const r = root.current.getBoundingClientRect()
    const from: Box = { x: r.left, y: r.top, w: r.width }
    const x0 = e.clientX, y0 = e.clientY
    moved.current = false
    const onMove = (m: PointerEvent) => {
      const dx = m.clientX - x0, dy = m.clientY - y0
      if (!moved.current && Math.hypot(dx, dy) < 4) return
      moved.current = true
      setBox(clampBox({ ...from, x: from.x + dx, y: from.y + dy }, innerWidth, innerHeight))
    }
    const onUp = () => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
      // The click that follows the release is the drag's own; let it go by before clicks count again.
      window.setTimeout(() => { moved.current = false }, 0)
    }
    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
  }
  const size = sizeIndex(box?.w ?? sizes(innerWidth, innerHeight)[1], innerWidth, innerHeight)
  /** Small, medium, large, then back to small. The bottom-right corner stays where it is, so the card grows up and left. */
  const cycle = () => {
    const r = root.current?.getBoundingClientRect()
    if (!r) return
    const w = sizes(innerWidth, innerHeight)[(size + 1) % 3]!
    setBox(clampBox({ w, x: r.right - w, y: r.bottom - heightOf(w) }, innerWidth, innerHeight))
  }
  const style: CSSProperties | undefined = box ? { left: box.x, top: box.y, right: 'auto', bottom: 'auto', width: box.w } : undefined
  return { style, moved, start, size, cycle }
}
