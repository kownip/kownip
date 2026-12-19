import { useEffect, useRef, type PointerEvent, type RefObject } from 'react'
import { reducedMotion } from '../motion/reducedMotion'

/** The magnifier: press and drag across a bar of items and its capsule becomes a lens that follows the pointer
    on an underdamped spring (a quick drag overshoots and stretches along its motion) while each item is
    magnified by how near the lens is. Letting go picks the item under the pointer. A plain click is untouched.

    The hook takes the bar's ref, owns the gesture and writes CSS variables on the bar; the bar's CSS owns the look. With prefix `p`
    it writes `--p-x --p-y --p-w --p-h` (the capsule's box in the bar), `--p-sx --p-sy` (stretch, only while
    scrubbing), `--p-on`, `data-scrub` on the bar, `data-pick` on the item under the lens and `--mag` (0 to 1)
    on every item. Position the capsule with the `translate` property, never `transform: translate`: the
    scrub rule scales it, and a transform would multiply the translation and make the lens drift. */
/** The lens at the moment it is let go, so that the bar can carry its movement on: its place and length along the axis
    (px), its speed (px per second) and how much longer it is drawn (0.05 is 5%). */
export interface LensAt { pos: number; size: number; speed: number; stretch: number }

export interface MagnifierOptions {
  /** The items the lens can land on, in order, hidden ones left out. */
  items: (bar: HTMLElement) => HTMLElement[]
  /** How this pointer scrubs, or null to leave it alone. `hold` is a press-and-hold time in ms that starts the
      scrub without moving (touch); `slop` is how far a drag must go before it starts. */
  gesture: (event: PointerEvent<HTMLElement>) => { vertical: boolean; slop: number; hold?: number } | null
  /** The item the capsule rests on, which the lens grows out of. */
  current: (bar: HTMLElement) => HTMLElement | undefined
  /** CSS variable prefix, e.g. `pill` for `--pill-x`. */
  prefix: string
  /** Most the lens stretches along its motion, as a fraction (0.12 is 12%). */
  stretchMax: number
  /** While scrubbing, the lens moved over a different item (a live preview of it), and then `undefined` when
      the gesture ends, just before `onPick` or `onCancel`. */
  onPreview?: (item: HTMLElement | undefined) => void
  /** The pointer was released over an item. */
  onPick: (item: HTMLElement, lens: LensAt) => void
  /** The gesture ended without a pick. */
  onCancel: (lens: LensAt) => void
}

const SPRING_K = 420
const SPRING_C = 25
const STRETCH_PER_PX_S = 1 / 8000
const SWALLOW_MS = 350

/** How much longer the lens is drawn at a speed. */
const stretchAt = (speed: number, max: number) => Math.min(Math.abs(speed) * STRETCH_PER_PX_S, max)

/** An item's box in the bar, from layout rather than from the screen: a magnified item is scaled, and
    measuring that would feed the magnification back into where the capsule goes. */
export const boxOf = (bar: HTMLElement, el: HTMLElement) => {
  const at = within(bar, el)
  return { left: at.left, top: at.top, width: el.offsetWidth, height: el.offsetHeight }
}

/** An item's place in the bar, which may be nested in wrappers that are themselves positioned (a menu's trigger). */
function within(bar: HTMLElement, el: HTMLElement) {
  let left = 0
  let top = 0
  for (let node: HTMLElement | null = el; node && node !== bar; node = node.offsetParent as HTMLElement | null) {
    left += node.offsetLeft
    top += node.offsetTop
  }
  // Offset parents can skip a static overflow container, even though its scroll changes the child's visible position.
  for (let node = el.parentElement; node && node !== bar; node = node.parentElement) {
    left -= node.scrollLeft
    top -= node.scrollTop
  }
  return { left, top }
}

/** Rest the capsule on an item. */
export function placeOn(bar: HTMLElement, prefix: string, el: HTMLElement) {
  const box = boxOf(bar, el)
  bar.style.setProperty(`--${prefix}-x`, `${box.left}px`)
  bar.style.setProperty(`--${prefix}-w`, `${box.width}px`)
  bar.style.setProperty(`--${prefix}-y`, `${box.top}px`)
  bar.style.setProperty(`--${prefix}-h`, `${box.height}px`)
}

interface Scrub {
  id: number
  vertical: boolean
  slop: number
  start: number
  last: number
  timer: number
  active: boolean
  pick?: HTMLElement
  /** The lens along its axis: where it is in the bar, how fast it moves, where the pointer wants it. */
  pos: number
  v: number
  target: number
  /** Its length along the axis, easing toward the size of the item it is nearest. */
  size: number
  targetSize: number
  raf: number
  at: number
}

export function useMagnifier(ref: RefObject<HTMLElement | null>, options: MagnifierOptions) {
  const latest = useRef(options)
  useEffect(() => { latest.current = options })
  const scrub = useRef<Scrub | null>(null)
  const swallowClick = useRef(false)

  // A pointer coordinate as a place in the bar's content, along the lens's axis. The items' offsets are in the bar's own
  // pixels, which a zoomed bar (or a zoomed parent) scales on the screen, so the pointer's distance is divided by the zoom.
  const inBar = (bar: HTMLElement, vertical: boolean, client: number) => {
    const r = bar.getBoundingClientRect()
    const zoom = bar.currentCSSZoom ?? 1
    return vertical
      ? (client - r.top) / zoom - bar.clientTop + bar.scrollTop
      : (client - r.left) / zoom - bar.clientLeft + bar.scrollLeft
  }

  // Where the pointer wants the lens, and which item it is over. The lens itself is moved by `frame`.
  const aim = (client: number) => {
    const bar = ref.current
    const state = scrub.current
    const all = bar && latest.current.items(bar)
    if (!bar || !state || !all || all.length === 0) return
    const v = state.vertical
    const start = (el: HTMLElement) => { const at = within(bar, el); return v ? at.top : at.left }
    const size = (el: HTMLElement) => (v ? el.offsetHeight : el.offsetWidth)
    const at = inBar(bar, v, client)
    let best = all[0]
    if (!best) return
    for (const el of all) {
      if (Math.abs(start(el) + size(el) / 2 - at) < Math.abs(start(best) + size(best) / 2 - at)) best = el
    }
    const first = all[0]
    const last = all[all.length - 1]
    const lo = first ? start(first) : 0
    const hi = last ? start(last) + size(last) : 0
    state.targetSize = size(best)
    // The lens is centred on the pointer, kept inside the row of items.
    state.target = Math.min(Math.max(at - state.targetSize / 2, lo), hi - state.targetSize)
    if (state.pick !== best) {
      state.pick?.removeAttribute('data-pick')
      best.setAttribute('data-pick', '')
      state.pick = best
      navigator.vibrate?.(5)
      latest.current.onPreview?.(best)
    }
  }

  // One frame of the lens: spring toward the pointer, stretch with the speed, and magnify each item by how
  // close the lens is to it. The magnification is continuous, so crossing from one item to the next never
  // snaps the size back.
  const frame = (now: number) => {
    const bar = ref.current
    const state = scrub.current
    if (!bar || !state) return
    const { prefix, stretchMax, items } = latest.current
    state.raf = requestAnimationFrame(frame)
    const dt = Math.min((now - state.at) / 1000, 0.032)
    state.at = now
    const still = reducedMotion()
    if (still) {
      state.pos = state.target
      state.size = state.targetSize
      state.v = 0
    } else {
      state.v += (SPRING_K * (state.target - state.pos) - SPRING_C * state.v) * dt
      state.pos += state.v * dt
      state.size += (state.targetSize - state.size) * Math.min(1, dt * 18)
    }
    const v = state.vertical
    const stretch = still ? 0 : stretchAt(state.v, stretchMax)
    bar.style.setProperty(`--${prefix}-${v ? 'y' : 'x'}`, `${state.pos.toFixed(1)}px`)
    bar.style.setProperty(`--${prefix}-${v ? 'h' : 'w'}`, `${state.size.toFixed(1)}px`)
    bar.style.setProperty(`--${prefix}-${v ? 'sy' : 'sx'}`, (1 + stretch).toFixed(3))
    bar.style.setProperty(`--${prefix}-${v ? 'sx' : 'sy'}`, (1 - stretch * 0.6).toFixed(3))
    bar.style.setProperty(`--${prefix}-on`, '1')
    const centre = state.pos + state.size / 2
    for (const el of items(bar)) {
      const length = v ? el.offsetHeight : el.offsetWidth
      const at = within(bar, el)
      const mid = (v ? at.top : at.left) + length / 2
      // Reduced motion: the lens follows the pointer, but the items do not grow.
      const near = still ? 0 : Math.max(0, 1 - Math.abs(mid - centre) / length)
      el.style.setProperty('--mag', (near * near * (3 - 2 * near)).toFixed(3))
    }
  }

  const begin = () => {
    const bar = ref.current
    const state = scrub.current
    if (!bar || !state || state.active) return
    const { current, items } = latest.current
    state.active = true
    bar.setAttribute('data-scrub', '')
    try { bar.setPointerCapture(state.id) } catch { /* the pointer is already gone */ }
    aim(state.last)
    // Grow from where the capsule rests, then travel to the pointer.
    const from = current(bar) ?? items(bar)[0]
    state.pos = from ? (state.vertical ? within(bar, from).top : within(bar, from).left) : state.target
    state.size = from ? (state.vertical ? from.offsetHeight : from.offsetWidth) : state.targetSize
    state.at = performance.now()
    state.raf = requestAnimationFrame(frame)
  }

  const end = (commit: boolean) => {
    const bar = ref.current
    const state = scrub.current
    scrub.current = null
    if (!bar || !state) return
    window.clearTimeout(state.timer)
    cancelAnimationFrame(state.raf)
    if (!state.active) return
    const { prefix, stretchMax, items, onPick, onCancel, onPreview } = latest.current
    const lens: LensAt = { pos: state.pos, size: state.size, speed: state.v, stretch: stretchAt(state.v, stretchMax) }
    onPreview?.(undefined)
    bar.removeAttribute('data-scrub')
    for (const name of ['sx', 'sy']) bar.style.removeProperty(`--${prefix}-${name}`)
    items(bar).forEach((el) => el.style.removeProperty('--mag'))
    state.pick?.removeAttribute('data-pick')
    if (commit && state.pick) {
      placeOn(bar, prefix, state.pick)
      onPick(state.pick, lens) // may click the item itself (a menu trigger), so this runs before the swallow below
    } else {
      onCancel(lens)
    }
    // The click that follows the release belongs to the gesture, not to an item.
    swallowClick.current = true
    window.setTimeout(() => { swallowClick.current = false }, SWALLOW_MS)
  }

  const props = {
    onPointerDown: (event: PointerEvent<HTMLElement>) => {
      if (event.pointerType === 'mouse' && event.button !== 0) return
      const how = latest.current.gesture(event)
      if (!how) return
      const bar = ref.current
      const target = event.target as Node
      if (!bar || !latest.current.items(bar).some((el) => el.contains(target))) return
      end(false)
      const coord = how.vertical ? event.clientY : event.clientX
      scrub.current = {
        id: event.pointerId,
        vertical: how.vertical,
        slop: how.slop,
        start: coord,
        last: coord,
        active: false,
        pos: 0,
        v: 0,
        target: 0,
        size: 0,
        targetSize: 0,
        raf: 0,
        at: 0,
        timer: how.hold ? window.setTimeout(begin, how.hold) : 0,
      }
    },
    onPointerMove: (event: PointerEvent<HTMLElement>) => {
      const state = scrub.current
      if (!state || event.pointerId !== state.id) return
      const coord = state.vertical ? event.clientY : event.clientX
      state.last = coord
      if (state.active) aim(coord)
      else if (Math.abs(coord - state.start) > state.slop) begin()
    },
    onPointerUp: () => end(true),
    onPointerCancel: () => end(false),
    onContextMenu: (event: React.MouseEvent) => { if (scrub.current) event.preventDefault() },
    // A link dragged from the bar would start the browser's own drag instead of the lens.
    onDragStart: (event: React.DragEvent) => event.preventDefault(),
    onClickCapture: (event: React.MouseEvent) => {
      if (!swallowClick.current) return
      event.preventDefault()
      event.stopPropagation()
    },
  }

  return props
}
