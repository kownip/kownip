import { useEffect } from 'react'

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

    // Where the chips rest: their top edge sits at the section's scroll-margin below the page top.
    const chipsTop = () => {
      const head = document.querySelector<HTMLElement>('.td-lhead')
      if (!head) return undefined
      const margin = parseFloat(getComputedStyle(head).scrollMarginTop) || 0
      return Math.max(0, Math.round(head.getBoundingClientRect().top + scrollY - margin))
    }
    const release = () => { animating = false }
    const goTo = (top: number) => {
      animating = true
      dest = top
      clearTimeout(guard)
      guard = setTimeout(release, 900) // never stay locked if the scroll is cut short
      scrollTo({ top, behavior: reduce ? 'auto' : 'smooth' })
    }

    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey || Math.abs(e.deltaY) < Math.abs(e.deltaX)) return
      if (animating) { // swallow the rest of the gesture, including trackpad momentum, until it has been quiet
        e.preventDefault()
        clearTimeout(quiet)
        quiet = setTimeout(() => { if (Math.abs(scrollY - dest) < 2) release() }, 120)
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
    const onScroll = () => { if (animating && Math.abs(scrollY - dest) < 2) { clearTimeout(quiet); quiet = setTimeout(release, 120) } }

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
