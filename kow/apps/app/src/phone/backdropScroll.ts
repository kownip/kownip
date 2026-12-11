// The phone backdrop's scroll effect (Home's hero and the Title page's header): as the page scrolls down, the backdrop
// moves up more slowly than the page (it lags) and dims to half by the time half the hero has left the screen.
import { useEffect, type RefObject } from 'react'
import './backdropScroll.css'

/** The share of the scroll the backdrop lags by: it moves at 0.6 of the page's speed. */
export const PARALLAX = 0.4
/** The dimmest the backdrop gets. */
export const DIM_TO = 0.5

/** The backdrop's offset (px, downwards) and opacity for a page scrolled `scrollY` px over a hero `height` px tall.
    Under reduced motion it does not move; it still dims. */
export function backdropStyle(scrollY: number, height: number, reduced: boolean): { y: number; opacity: number } {
  const y = Math.max(0, scrollY)
  const half = Math.max(1, height / 2)
  const progress = Math.min(1, y / half)
  return { y: reduced ? 0 : Math.min(y, height) * PARALLAX, opacity: 1 - (1 - DIM_TO) * progress }
}

/** True when CSS scroll-driven animations work here (Safari 26+, Chrome 115+). */
export function scrollDriven(): boolean {
  return typeof CSS !== 'undefined' && typeof CSS.supports === 'function' && CSS.supports('animation-timeline: scroll()')
}

/** Writes `--bd-y` and `--bd-o` on `el` from the scroll of the window (or of the sheet `el` is in), once per frame. The CSS moves and dims only the backdrop
    layer with them (transform and opacity). Off while `on` is false. */
export function useBackdropScroll(el: RefObject<HTMLElement | null>, on: boolean) {
  useEffect(() => {
    const node = el.current
    if (!node || !on) return
    // Where the browser runs scroll-driven animations, the CSS does it on the compositor (backdropScroll.css): no script,
    // so the backdrop never lags a frame behind the page as a scroll listener does on iOS.
    if (scrollDriven()) return
    const reduced = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false
    // Inside a sheet (a title page in a bottom sheet) the sheet's body scrolls, not the window.
    const box = node.closest<HTMLElement>('.drawer-body')
    const target: HTMLElement | Window = box ?? window
    let frame = 0
    const apply = () => {
      frame = 0
      // While a sheet pins the page (useScrollLock), scrollY reads 0: keep the backdrop where it was.
      if (!box && document.documentElement.hasAttribute('data-scroll-locked')) return
      const { y, opacity } = backdropStyle(box ? box.scrollTop : window.scrollY, node.offsetHeight, reduced)
      node.style.setProperty('--bd-y', `${y.toFixed(1)}px`)
      node.style.setProperty('--bd-o', opacity.toFixed(3))
    }
    const onScroll = () => { if (!frame) frame = requestAnimationFrame(apply) }
    apply()
    target.addEventListener('scroll', onScroll, { passive: true })
    return () => {
      target.removeEventListener('scroll', onScroll)
      cancelAnimationFrame(frame)
      node.style.removeProperty('--bd-y')
      node.style.removeProperty('--bd-o')
    }
  }, [el, on])
}
