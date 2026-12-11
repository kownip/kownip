import { useEffect, useState, type RefObject } from 'react'

/** Past this much scroll the header may hide; nearer the top it always shows. */
const TOP_ZONE = 72
/** A scroll step smaller than this is jitter, not a direction. */
const STEP = 8

/**
 * True while the header should be tucked away: the person is scrolling down the body. Scrolling back
 * up, or being near the top, brings it back. Re-keyed by `resetKey` so a new page starts shown.
 */
export function useHideOnScroll(scroller: RefObject<HTMLElement | null> | 'window', resetKey: string): boolean {
  const [hidden, setHidden] = useState(false)

  // A new page starts shown. Adjusting state during render is the documented way to reset it on a key.
  const [page, setPage] = useState(resetKey)
  if (page !== resetKey) {
    setPage(resetKey)
    setHidden(false)
  }

  useEffect(() => {
    // 'window': the page itself scrolls (Home, a title), so the events come from the window and the position from the root.
    const el = scroller === 'window' ? document.scrollingElement as HTMLElement | null : scroller.current
    const source: HTMLElement | Window | null = scroller === 'window' ? window : el
    if (!el || !source) return
    let last = el.scrollTop
    const onScroll = () => {
      if (document.documentElement.hasAttribute('data-scroll-locked')) { last = Math.max(0, el.scrollTop); return }
      // iOS rubber-banding reports negative and past-the-end values; clamp so they read as no movement.
      const top = Math.min(Math.max(0, el.scrollTop), el.scrollHeight - el.clientHeight)
      const delta = top - last
      if (top <= TOP_ZONE) {
        setHidden(false)
        last = top
      } else if (Math.abs(delta) >= STEP) {
        setHidden(delta > 0)
        last = top
      }
    }
    // A finger is a more direct signal than the scroll position: some phone browsers report scroll
    // events coarsely, or move the scroll box as their own toolbar resizes the viewport, so the
    // position alone can miss a scroll back up. A finger moving down the screen is scrolling up.
    let fingerY = 0
    const onTouchStart = (event: TouchEvent) => { fingerY = event.touches[0]?.clientY ?? 0 }
    const onTouchMove = (event: TouchEvent) => {
      const y = event.touches[0]?.clientY
      if (y === undefined) return
      const dy = y - fingerY
      if (Math.abs(dy) < STEP) return
      fingerY = y
      if (dy > 0) setHidden(false)
      else if (el.scrollTop > TOP_ZONE) setHidden(true)
      last = Math.max(0, el.scrollTop)
    }
    const onTouchStartEvent = onTouchStart as EventListener
    const onTouchMoveEvent = onTouchMove as EventListener
    source.addEventListener('scroll', onScroll, { passive: true })
    source.addEventListener('touchstart', onTouchStartEvent, { passive: true })
    source.addEventListener('touchmove', onTouchMoveEvent, { passive: true })
    return () => {
      source.removeEventListener('scroll', onScroll)
      source.removeEventListener('touchstart', onTouchStartEvent)
      source.removeEventListener('touchmove', onTouchMoveEvent)
    }
  }, [scroller, resetKey])

  return hidden
}
