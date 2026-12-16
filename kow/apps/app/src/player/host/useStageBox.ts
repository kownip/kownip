import { useLayoutEffect, type RefObject } from 'react'

/** Follows the slot's box: the player's `--stage-*` variables hold its place on the window, and `--stage-clip` how far the top
    bar covers it. They change on a resize of the slot or the window and on a scroll, at most once per frame. */
export function useStageBox(root: RefObject<HTMLElement | null>, slot: HTMLElement | null) {
  useLayoutEffect(() => {
    const el = root.current
    if (!el || !slot) return
    let frame = 0
    const place = () => {
      frame = 0
      const r = slot.getBoundingClientRect()
      // The page's top bar floats over the content: the picture goes under it, not over it.
      const bar = document.querySelector('.hm-bar')?.getBoundingClientRect()
      const clip = bar ? Math.max(0, bar.bottom + 8 - r.top) : 0
      el.style.setProperty('--stage-x', `${r.left}px`)
      el.style.setProperty('--stage-y', `${r.top}px`)
      el.style.setProperty('--stage-w', `${r.width}px`)
      el.style.setProperty('--stage-h', `${r.height}px`)
      el.style.setProperty('--stage-clip', `${Math.min(clip, r.height)}px`)
    }
    const soon = () => { if (!frame) frame = requestAnimationFrame(place) }
    place()
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(soon)
    observer?.observe(slot)
    observer?.observe(document.body) // content above the slot can move it without resizing it
    window.addEventListener('resize', soon)
    window.addEventListener('scroll', soon, { capture: true, passive: true })
    return () => {
      cancelAnimationFrame(frame)
      observer?.disconnect()
      window.removeEventListener('resize', soon)
      window.removeEventListener('scroll', soon, { capture: true })
      for (const name of ['x', 'y', 'w', 'h', 'clip']) el.style.removeProperty(`--stage-${name}`)
    }
  }, [root, slot])
}
