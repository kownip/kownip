import { useEffect } from 'react'

/** Where the season chips rest: their top edge sits at the section's scroll-margin below the page top. */
function chipsTop() {
  const head = document.querySelector<HTMLElement>('.td-lhead')
  if (!head) return undefined
  const margin = parseFloat(getComputedStyle(head).scrollMarginTop) || 0
  return Math.max(0, Math.round(head.getBoundingClientRect().top + scrollY - margin))
}

/** How long the wheel has to be silent before a jump is over: trackpad momentum can pause this long mid-tail. */
const QUIET_MS = 160

/**
 * A series page has two rest positions: the very top (the hero) and the season chips just under the bar.
 * CSS scroll-snap alone waits for the scroll to end, which feels slow, so a wheel or trackpad gesture jumps to the
 * other position the moment it starts. CSS snap stays as the fallback for touch and the keyboard.
 */
export function useTitleSnap(enabled: boolean) {
  useEffect(() => {
    if (!enabled) return
    const reduce = !!matchMedia?.('(prefers-reduced-motion: reduce)').matches
    let animating = false
    let dest = 0
    let quiet: ReturnType<typeof setTimeout> | undefined
    let guard: ReturnType<typeof setTimeout> | undefined
    let lastWheel = 0

    const release = () => { animating = false }
    // The forced release after a jump waits for the wheel to go quiet, so a long momentum tail is never taken for a new swipe.
    const settle = () => {
      if (performance.now() - lastWheel < QUIET_MS) { guard = setTimeout(settle, 100); return }
      release()
    }
    const goTo = (top: number) => {
      animating = true
      dest = top
      clearTimeout(guard)
      guard = setTimeout(settle, 900) // never stay locked if the scroll is cut short
      scrollTo({ top, behavior: reduce ? 'auto' : 'smooth' })
    }

    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || Math.abs(e.deltaY) < Math.abs(e.deltaX)) return
      lastWheel = performance.now()
      if (animating) { // swallow the rest of the gesture, including trackpad momentum, until it has been quiet
        e.preventDefault()
        clearTimeout(quiet)
        quiet = setTimeout(() => { if (Math.abs(scrollY - dest) < 2) release() }, QUIET_MS)
        return
      }
      if (Math.abs(e.deltaY) < 2) return
      const target = chipsTop()
      if (target === undefined || target < 8) return
      const down = e.deltaY > 0
      if (down && scrollY < target - 1) { e.preventDefault(); goTo(target) }
      else if (!down && scrollY > 1) {
        // The list scrolls itself first; only at its top does the page go back to the hero.
        const list = e.target instanceof Element ? e.target.closest<HTMLElement>('.td-scroll') : null
        if (list && list.scrollTop > 0) return
        e.preventDefault()
        goTo(0)
      }
    }
    const onScroll = () => { if (animating && Math.abs(scrollY - dest) < 2) { clearTimeout(quiet); quiet = setTimeout(release, QUIET_MS) } }

    addEventListener('wheel', onWheel, { passive: false })
    addEventListener('scroll', onScroll, { passive: true })
    return () => {
      removeEventListener('wheel', onWheel)
      removeEventListener('scroll', onScroll)
      clearTimeout(quiet)
      clearTimeout(guard)
    }
  }, [enabled])
}
