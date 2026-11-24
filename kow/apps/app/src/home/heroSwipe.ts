// Swiping the Home hero at phone width: the page follows the finger, snaps to the next or previous page past a quarter of
// the width or on a fast flick, and stretches like a rubber band at the first and last page.
import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from 'react'

/** Past this share of the width a release turns the page. */
export const SWIPE_THRESHOLD = 0.25
/** A release faster than this (px per ms) turns the page, however short the drag. */
export const FLICK_VELOCITY = 0.5
/** A flick must still move this far (px), so a tap with a twitch is not a flick. */
export const FLICK_MIN = 12
/** How far the finger moves before the gesture picks an axis (px). */
export const AXIS_SLOP = 10
/** The rubber band's stiffness: lower stretches less. */
const RUBBER = 0.55

export interface Neighbours { hasPrevious: boolean; hasNext: boolean }

/** The axis a drag takes once it is past the slop: `x` only when it is mostly sideways, else `y` (the page scrolls). */
export function swipeAxis(dx: number, dy: number, slop = AXIS_SLOP): 'x' | 'y' | null {
  if (Math.hypot(dx, dy) < slop) return null
  return Math.abs(dx) > Math.abs(dy) * 1.2 ? 'x' : 'y'
}

/** A drag of `dx` past an end, damped: it moves less the further it goes and never reaches `width`. */
export function rubberBand(dx: number, width: number): number {
  if (!width) return 0
  const d = Math.abs(dx)
  return Math.sign(dx) * (1 - 1 / ((d * RUBBER) / width + 1)) * width
}

/** Where the page sits for a finger at `dx`: with the finger where there is a page to go to, damped where there is none.
    A negative `dx` (the finger moves left) brings the next page in. */
export function dragOffset(dx: number, width: number, { hasPrevious, hasNext }: Neighbours): number {
  const open = dx < 0 ? hasNext : hasPrevious
  return open ? Math.max(-width, Math.min(width, dx)) : rubberBand(dx, width)
}

/** What a release does: 1 shows the next page, -1 the previous one, 0 springs back. `velocity` is px per ms, negative to
    the left. */
export function swipeStep({ dx, width, velocity, hasPrevious, hasNext }: { dx: number; width: number; velocity: number } & Neighbours): -1 | 0 | 1 {
  if (!width || dx === 0) return 0
  const direction = dx < 0 ? 1 : -1
  if (direction === 1 ? !hasNext : !hasPrevious) return 0
  const far = Math.abs(dx) >= width * SWIPE_THRESHOLD
  const flick = Math.abs(dx) >= FLICK_MIN && Math.abs(velocity) >= FLICK_VELOCITY && Math.sign(velocity) === Math.sign(dx)
  return far || flick ? direction : 0
}

interface Options extends Neighbours {
  enabled: boolean
  /** Changes when the shown page changes: the page then rests at 0 again. */
  pageKey: string
  onStep: (direction: number) => void
  /** True while a finger (or the mouse) holds the hero. */
  onHold?: (held: boolean) => void
}

/** The time a turned page takes to slide out before the next one takes its place (ms): the CSS transition is
    `--dur-slow`, so this only covers a missed `transitionend`. */
const SETTLE_FALLBACK = 600

/** Drives `--hero-drag` (and `data-hero-dragging` while the finger is down) on the hero, which HomePage.css turns into the
    page, and its neighbours, following the finger. Returns `turn(direction)`, which slides a page out the same way, for the
    auto-advance. */
export function useHeroSwipe(hero: RefObject<HTMLElement | null>, { enabled, hasPrevious, hasNext, pageKey, onStep, onHold }: Options) {
  const live = useRef({ hasPrevious, hasNext, onStep, onHold })
  useLayoutEffect(() => { live.current = { hasPrevious, hasNext, onStep, onHold } })
  const turning = useRef(false)

  const turn = useCallback((direction: number) => {
    const el = hero.current
    if (!el || turning.current) return
    turning.current = true
    el.removeAttribute('data-hero-dragging')
    el.style.setProperty('--hero-drag', `${-direction * el.offsetWidth}px`)
    let done = false
    const finish = () => {
      if (done) return
      done = true
      el.removeEventListener('transitionend', onEnd)
      window.clearTimeout(timer)
      live.current.onStep(direction)
    }
    const onEnd = (event: TransitionEvent) => { if (event.propertyName === 'translate') finish() }
    el.addEventListener('transitionend', onEnd)
    // Under reduced motion the page changes at once: there is no slide to wait for.
    const reduced = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false
    const timer = window.setTimeout(finish, reduced ? 0 : SETTLE_FALLBACK)
  }, [hero])

  // A new page has taken the place of the one that slid out: put it back at 0 with no slide.
  useLayoutEffect(() => {
    const el = hero.current
    turning.current = false
    if (!el || !el.style.getPropertyValue('--hero-drag')) return
    el.setAttribute('data-hero-dragging', '')
    el.style.removeProperty('--hero-drag')
    void el.offsetWidth
    const frame = requestAnimationFrame(() => el.removeAttribute('data-hero-dragging'))
    return () => cancelAnimationFrame(frame)
  }, [hero, pageKey])

  useEffect(() => {
    const el = hero.current
    if (!el || !enabled) return
    let start: { id: number; x: number; y: number; t: number } | null = null
    let axis: 'x' | 'y' | null = null
    let last = { x: 0, t: 0 }
    let velocity = 0
    let swallow = false

    const reset = () => {
      if (start) live.current.onHold?.(false)
      start = null
      axis = null
    }
    const down = (event: PointerEvent) => {
      if (start || turning.current || !event.isPrimary || (event.pointerType === 'mouse' && event.button !== 0)) return
      start = { id: event.pointerId, x: event.clientX, y: event.clientY, t: event.timeStamp }
      last = { x: event.clientX, t: event.timeStamp }
      velocity = 0
      axis = null
      live.current.onHold?.(true)
    }
    const move = (event: PointerEvent) => {
      if (!start || event.pointerId !== start.id) return
      const dx = event.clientX - start.x
      const dy = event.clientY - start.y
      if (!axis) {
        axis = swipeAxis(dx, dy)
        if (axis === 'y') { reset(); return }
        if (axis !== 'x') return
        el.setPointerCapture?.(event.pointerId)
        el.setAttribute('data-hero-dragging', '')
      }
      const dt = event.timeStamp - last.t
      if (dt > 0) velocity = 0.8 * ((event.clientX - last.x) / dt) + 0.2 * velocity
      last = { x: event.clientX, t: event.timeStamp }
      el.style.setProperty('--hero-drag', `${dragOffset(dx, el.offsetWidth, live.current)}px`)
      event.preventDefault()
    }
    const up = (event: PointerEvent) => {
      if (!start || event.pointerId !== start.id) return
      const dragged = axis === 'x'
      const dx = event.clientX - start.x
      // A finger that stopped before it let go is not a flick.
      const still = event.timeStamp - last.t > 80
      reset()
      if (!dragged) return
      swallow = true
      window.setTimeout(() => { swallow = false }, 0)
      el.removeAttribute('data-hero-dragging')
      const step = event.type === 'pointercancel' ? 0 : swipeStep({ dx, width: el.offsetWidth, velocity: still ? 0 : velocity, ...live.current })
      if (step) turn(step)
      else el.style.removeProperty('--hero-drag')
    }
    // The click that ends a drag is the drag's own, not a press on what is under the finger.
    const click = (event: MouseEvent) => { if (swallow) { event.preventDefault(); event.stopPropagation(); swallow = false } }
    const nativeDrag = (event: DragEvent) => event.preventDefault()
    el.addEventListener('pointerdown', down)
    el.addEventListener('pointermove', move)
    el.addEventListener('pointerup', up)
    el.addEventListener('pointercancel', up)
    el.addEventListener('click', click, true)
    el.addEventListener('dragstart', nativeDrag)
    return () => {
      el.removeEventListener('pointerdown', down)
      el.removeEventListener('pointermove', move)
      el.removeEventListener('pointerup', up)
      el.removeEventListener('pointercancel', up)
      el.removeEventListener('click', click, true)
      el.removeEventListener('dragstart', nativeDrag)
      el.removeAttribute('data-hero-dragging')
      el.style.removeProperty('--hero-drag')
      if (start) live.current.onHold?.(false)
    }
  }, [hero, enabled, pageKey, turn])

  return turn
}
