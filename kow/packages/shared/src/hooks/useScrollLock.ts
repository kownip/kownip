import { useLayoutEffect } from 'react'

let locks = 0
let saved = 0

/** Take one lock on the page's scroll; the page stays still until the last lock is let go. iOS Safari ignores
    `overflow: hidden` on the body, so the body is pinned with `position: fixed` at the saved offset, and the offset is
    put back when the last lock goes. `html[data-scroll-locked]` tells scroll followers (the hiding top bar, the
    backdrop's parallax) to ignore what happens meanwhile. */
export function lockScroll(): () => void {
  if (locks++ === 0) {
    saved = window.scrollY
    const body = document.body.style
    body.position = 'fixed'
    body.top = `-${saved}px`
    body.left = '0'
    body.right = '0'
    body.width = '100%'
    document.documentElement.setAttribute('data-scroll-locked', '')
  }
  let released = false
  return () => {
    if (released) return
    released = true
    if (--locks > 0) return
    const body = document.body.style
    body.position = ''
    body.top = ''
    body.left = ''
    body.right = ''
    body.width = ''
    window.scrollTo(0, saved)
    document.documentElement.removeAttribute('data-scroll-locked')
  }
}

/** Locks the page's scroll while `on`. */
export function useScrollLock(on: boolean) {
  useLayoutEffect(() => (on ? lockScroll() : undefined), [on])
}
