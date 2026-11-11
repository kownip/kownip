import { useSyncExternalStore } from 'react'

/** Where the search panel has been dragged to, as an offset from its default spot (centred near the top of the page),
    and whether it has been enlarged. Both live in memory only: they outlast closing the panel, not a reload, and
    nothing is sent to moss. */
export interface Spot { x: number; y: number }

const HOME: Spot = { x: 0, y: 0 }
let spot = HOME
const listeners = new Set<() => void>()
const subscribe = (fn: () => void) => { listeners.add(fn); return () => { listeners.delete(fn) } }

export const getSpot = () => spot
export function setSpot(next: Spot) {
  if (next.x === spot.x && next.y === spot.y) return
  spot = next.x === 0 && next.y === 0 ? HOME : next
  listeners.forEach((fn) => fn())
}
export const resetSpot = () => setSpot(HOME)
export const isMoved = (s: Spot) => s !== HOME
export const useSpot = () => useSyncExternalStore(subscribe, getSpot)

let large = false
export const getLarge = () => large
export function toggleLarge() { large = !large; listeners.forEach((fn) => fn()) }
export const useLarge = () => useSyncExternalStore(subscribe, getLarge)

/** How much bigger the result posters are when the panel is enlarged (the CSS reads it as `--finder-s`). */
export const FINDER_SCALE = 2.4

/** How tall the results list is when the panel is enlarged: the group heading, three results and half of a fourth, so the
    list is seen to go on (see `keptResults` for the CSS behind the numbers). */
export const LARGE_LIST = 36 + 3 * (Math.round(48 * FINDER_SCALE) + 16 + 2) + Math.round((Math.round(48 * FINDER_SCALE) + 16) / 2)

/** The least the panel shows of its results: 4 items, or 3 enlarged, whose posters are bigger, with the group heading
    above them. The panel is never moved so far down that it would show fewer, and below that the results shrink to
    the window and scroll. `drawn` is how far down the list the last of those items ends as drawn (fewer, if there are
    not that many); it wins when known, since rows differ (a recent search keeps a small placeholder when enlarged).
    Without it, the estimate is the CSS of a result (a poster 48px high, 8px of padding above and below), of the list
    (2px between results) and of a heading (24px and 12px of margin). */
export function keptResults(large: boolean, drawn = 0): number {
  if (drawn > 0) return drawn
  const rows = large ? 3 : 4
  const one = Math.round(48 * (large ? FINDER_SCALE : 1)) + 16
  return 36 + rows * one + (rows - 1) * 2
}

/** The spot nearest `to` that keeps a panel inside the viewport: `edge` from its sides and top, and its bottom, where
    only `tall` (its controls and a little of the results, which scroll) has to fit. `rect` is where the panel is now,
    standing at `from`. */
export function fitSpot(rect: { left: number; right: number; top: number }, from: Spot, to: Spot, view: { width: number; height: number }, edge: number, tall: number): Spot {
  const left = rect.left + to.x - from.x
  const right = rect.right + to.x - from.x
  const top = rect.top + to.y - from.y
  let { x, y } = to
  if (left < edge) x += edge - left
  else if (right > view.width - edge) x -= right - (view.width - edge)
  if (top < edge) y += edge - top
  else if (top > view.height - edge - tall) y -= top - (view.height - edge - tall)
  return { x: Math.round(x), y: Math.round(y) }
}
