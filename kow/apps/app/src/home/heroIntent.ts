import { useEffect, useRef, type RefObject } from 'react'
import { isKeyboardInput } from '@kow/shared'

export interface Point { x: number; y: number }

/** True when `p` lies inside the triangle `a`, `b`, `c` (edges included). */
export function inTriangle(a: Point, b: Point, c: Point, p: Point): boolean {
  const side = (u: Point, v: Point) => (v.x - u.x) * (p.y - u.y) - (v.y - u.y) * (p.x - u.x)
  const s1 = side(a, b)
  const s2 = side(b, c)
  const s3 = side(c, a)
  return !((s1 < 0 || s2 < 0 || s3 < 0) && (s1 > 0 || s2 > 0 || s3 > 0))
}

/** True when `p` lies inside the triangle from `apex` to the two bottom corners of `box`: the
    pointer is on its way up to the box, so cards it crosses on the way should not take over. */
export function headsFor(apex: Point, p: Point, box: Pick<DOMRect, 'left' | 'right' | 'bottom'>): boolean {
  if (p.y >= apex.y) return false // not rising
  return inTriangle(apex, { x: box.left, y: box.bottom }, { x: box.right, y: box.bottom }, p)
}

/** How many recent pointer samples the apex looks back over. */
const TRAIL = 5
/** A held card still takes over once the pointer has rested this long (ms). */
const REST = 200

/** The "safe triangle" for a hero that follows hovered cards: while the pointer is heading from
    one card up toward `target`, cards it grazes on the way are held back. `enter` and `leave`
    go on the cards' pointer events; `now` skips the wait (keyboard focus). */
export function useHeroIntent<T>(target: RefObject<HTMLElement | null>, commit: (item: T, source: 'pointer' | 'focus') => void, cancelPointer?: () => void, cancelFocus?: () => void) {
  const trail = useRef<Point[]>([])
  const held = useRef<{ item: T; timer: number } | null>(null)
  const commitRef = useRef(commit)
  useEffect(() => { commitRef.current = commit })

  useEffect(() => {
    const drop = () => { if (held.current) window.clearTimeout(held.current.timer); held.current = null }
    const toward = (p: Point) => {
      const box = target.current?.getBoundingClientRect()
      const apex = trail.current[0]
      return !!box && !!apex && headsFor(apex, p, box)
    }
    const release = () => {
      const h = held.current
      held.current = null
      if (h && !isKeyboardInput()) commitRef.current(h.item, 'pointer')
    }
    const move = (e: PointerEvent) => {
      if (e.pointerType === 'touch') return
      const p = { x: e.clientX, y: e.clientY }
      trail.current.push(p)
      if (trail.current.length > TRAIL) trail.current.shift()
      const h = held.current
      if (!h) return
      window.clearTimeout(h.timer)
      if (toward(p)) h.timer = window.setTimeout(release, REST)
      else release()
    }
    document.addEventListener('pointermove', move, { passive: true })
    return () => { document.removeEventListener('pointermove', move); drop() }
  }, [target])

  const clear = () => { if (held.current) window.clearTimeout(held.current.timer); held.current = null }
  return {
    enter(item: T, e: { clientX: number; clientY: number }) {
      clear()
      const box = target.current?.getBoundingClientRect()
      const apex = trail.current[0]
      if (box && apex && headsFor(apex, { x: e.clientX, y: e.clientY }, box)) {
        held.current = { item, timer: window.setTimeout(() => { held.current = null; if (!isKeyboardInput()) commit(item, 'pointer') }, REST) }
      } else commit(item, 'pointer')
    },
    leave() { clear(); cancelPointer?.() },
    now(item: T) { clear(); commit(item, 'focus') },
    blur() { cancelFocus?.() },
  }
}
