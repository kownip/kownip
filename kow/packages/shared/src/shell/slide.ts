import { flushSync } from 'react-dom'
import type { NavigateFunction } from 'react-router'

/** A move within one area: the page fades out, then the router swaps it and the new page's own fade-in plays. No view
    transition, so the rail (and its glide) is never frozen under a snapshot, and nothing is photographed. */
async function fadeOut() {
  const page = document.querySelector<HTMLElement>('.canvas > .page')
  if (!page || typeof page.animate !== 'function' || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) return
  const css = getComputedStyle(document.documentElement)
  const duration = parseFloat(css.getPropertyValue('--dur-fast')) || 150
  const easing = css.getPropertyValue('--ease-soft').trim() || 'ease'
  const fade = page.animate({ opacity: [1, 0] }, { duration, easing, fill: 'forwards' })
  // A hidden tab does not tick animations, so never wait on one for longer than it should take.
  await Promise.race([fade.finished.catch(() => undefined), new Promise((resolve) => window.setTimeout(resolve, duration + 100))])
}

/** While a view transition runs the live page sits under its snapshots and cannot be hovered or clicked. Rather than make
    people wait, end the transition (it jumps to its final state) as soon as the pointer travels a few pixels or anything is
    pressed, so the page underneath is usable again at once. */
function endOnInput(transition: ReturnType<Document['startViewTransition']>) {
  let origin: { x: number; y: number } | undefined
  const stop = () => transition.skipTransition()
  const move = (event: PointerEvent) => {
    origin ??= { x: event.clientX, y: event.clientY }
    if (Math.hypot(event.clientX - origin.x, event.clientY - origin.y) > 4) stop()
  }
  const options = { capture: true, passive: true } as const
  window.addEventListener('pointermove', move, options)
  for (const type of ['pointerdown', 'keydown', 'wheel'] as const) window.addEventListener(type, stop, options)
  void transition.finished.catch(() => undefined).finally(() => {
    window.removeEventListener('pointermove', move, options)
    for (const type of ['pointerdown', 'keydown', 'wheel'] as const) window.removeEventListener(type, stop, options)
  })
}

/** Move between two pages that share the shell (header and rail) by swiping the rail: forward pushes it
    left, back pushes it right, while the page fades out at the click and the new one fades in. The browser animates the
    rail as a view transition, and `data-slide` on `<html>` picks the
    direction for the CSS in `Shell.css`. The router commits synchronously (`useTransitions={false}`) so the new page
    is in the DOM for the browser's "after" snapshot. Without view transitions it just navigates. */
export async function slideTo(navigate: NavigateFunction, to: string, direction: 'forward' | 'back' | 'fade' = 'forward', preload?: () => Promise<unknown>) {
  // A lazy page must be loaded first, or the transition would capture its loading fallback.
  if (preload) await preload().catch(() => undefined)
  const go = () => flushSync(() => navigate(to))
  if (direction === 'fade') { await fadeOut(); go(); return }
  if (!('startViewTransition' in document) || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) { go(); return }
  const root = document.documentElement
  root.dataset.slide = direction
  const transition = document.startViewTransition(go)
  endOnInput(transition)
  void transition.finished.finally(() => { delete root.dataset.slide })
}

type Area = 'preferences' | 'admin'
const areaOf = (hash: string): Area | undefined => (/^#\/admin(\/|$)/.test(hash) ? 'admin' : /^#\/preferences(\/|$)/.test(hash) ? 'preferences' : undefined)

/** The browser's own back and forward (Alt+Arrow, a mouse button, a swipe) change the route without going through
    `slideTo`, and the router repaints at once, leaving nothing to animate from. This catches the `popstate` first, holds it
    back, and replays it inside a view transition: preferences to admin swipes, a move within one area fades.
    Call it once at start-up, before the router mounts, so this listener runs first. Other routes are left alone. */
export function animateHistory(preload?: (hash: string) => Promise<unknown> | undefined) {
  let from = location.hash
  let replaying = false
  for (const method of ['pushState', 'replaceState'] as const) {
    const original = history[method].bind(history)
    history[method] = (...args: Parameters<History['pushState']>) => {
      original(...args)
      from = location.hash
    }
  }
  window.addEventListener('popstate', (event) => {
    const before = from
    from = location.hash
    if (replaying) return
    const a = areaOf(before)
    const b = areaOf(location.hash)
    if (!a || !b || !('startViewTransition' in document) || window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) return
    event.stopImmediatePropagation()
    const target = location.hash
    const direction = a === b ? 'fade' : b === 'admin' ? 'forward' : 'back'
    void (async () => {
      await preload?.(target)?.catch(() => undefined)
      const replay = () => {
        replaying = true
        try { flushSync(() => window.dispatchEvent(new PopStateEvent('popstate', { state: history.state }))) } finally { replaying = false }
      }
      if (direction === 'fade') { await fadeOut(); replay(); return }
      const root = document.documentElement
      root.dataset.slide = direction
      const transition = document.startViewTransition(replay)
      endOnInput(transition)
      void transition.finished.finally(() => { delete root.dataset.slide })
    })()
  }, { capture: true })
}
