import { reducedMotion, watchReducedMotion } from '../motion/reducedMotion'

/** The pointer's light on lit edges. Call once at start-up; it returns a function that undoes it.
    It does nothing without a mouse or trackpad (phones and TVs), and it goes off while motion is
    reduced; a phone app could feed the same two variables from the gyroscope instead. See MATERIALS.md, "Sheen". */

/** The roles that are lit. Tip, pending and well have no edge to light. `edge` has nothing but the lit edge. A panel is
    not lit: it only holds things, and the light means something can be used (the controls in it light on their own). */
const LIT = ['bar', 'side-rail', 'menu', 'sheet', 'toast', 'control', 'tile', 'edge']
const SELECTOR = LIT.map((role) => `[data-material="${role}"]`).join(',')
/** An element farther than this from the pointer (px) is switched off, so most edges cost nothing. */
const REACH = 520

export function installSheen(): () => void {
  if (typeof matchMedia !== 'function' || !matchMedia('(hover: hover) and (pointer: fine)').matches) return () => undefined
  let off: (() => void) | undefined
  const follow = () => {
    if (reducedMotion()) { off?.(); off = undefined }
    else off ??= lightEdges()
  }
  follow()
  const unwatch = watchReducedMotion(follow)
  return () => { unwatch(); off?.() }
}

function lightEdges(): () => void {
  const root = document.documentElement
  root.setAttribute('data-sheen', '')
  let x = -1
  let y = -1
  let frame = 0

  /* The lit elements are cached; a mutation just marks the list stale. */
  let lit: HTMLElement[] = []
  let stale = true
  const watcher = new MutationObserver(() => { stale = true })
  watcher.observe(document.body, { childList: true, subtree: true })

  const paint = () => {
    frame = 0
    if (stale) { lit = [...document.querySelectorAll<HTMLElement>(SELECTOR)]; stale = false }
    /* Read every rect first, then write, so the browser lays out once instead of once per element. */
    const rects = lit.map((el) => el.getBoundingClientRect())
    /* The spot's place is written in the element's own pixels, which a zoomed element (or parent) scales on the screen. */
    const zooms = lit.map((el) => el.currentCSSZoom ?? 1)
    /* Only clickable things light all round: a tile inside a button or link counts the whole control. */
    const hosts = lit.map((el, i) => {
      const host = el.closest('button, a')
      return host && host !== el ? host.getBoundingClientRect() : host ? rects[i] : null
    })
    lit.forEach((el, i) => {
      const r = rects[i]
      const h = hosts[i]
      if (!r) return
      const inside = !!h && x >= h.left && x <= h.right && y >= h.top && y <= h.bottom
      if (el.hasAttribute('data-sheen-in') !== inside) el.toggleAttribute('data-sheen-in', inside)
      const dx = Math.max(r.left - x, 0, x - r.right)
      const dy = Math.max(r.top - y, 0, y - r.bottom)
      const near = x >= 0 && Math.hypot(dx, dy) < REACH
      if (near) {
        const zoom = zooms[i] ?? 1
        el.style.setProperty('--sheen-x', `${Math.round((x - r.left) / zoom)}px`)
        el.style.setProperty('--sheen-y', `${Math.round((y - r.top) / zoom)}px`)
      }
      const o = near ? '1' : '0'
      if (el.dataset.sheenOn !== o) {
        el.dataset.sheenOn = o
        el.style.setProperty('--sheen-o', o)
      }
    })
  }
  const schedule = () => { frame ||= requestAnimationFrame(paint) }
  const move = (e: PointerEvent) => {
    if (e.pointerType === 'touch') return
    x = e.clientX
    y = e.clientY
    schedule()
  }
  const leave = () => { x = -1; y = -1; schedule() }

  document.addEventListener('pointermove', move, { passive: true })
  document.addEventListener('pointerleave', leave)
  window.addEventListener('scroll', schedule, { passive: true, capture: true })
  return () => {
    document.removeEventListener('pointermove', move)
    document.removeEventListener('pointerleave', leave)
    window.removeEventListener('scroll', schedule, { capture: true })
    cancelAnimationFrame(frame)
    watcher.disconnect()
    root.removeAttribute('data-sheen')
  }
}
