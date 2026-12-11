// The message of a page or a list with nothing in it: centred, muted text, with an optional icon above and an optional
// action below. At phone width it fills the free height under the content above it (down to the tab strip) and
// centres the message there, without making the page scroll.
import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { usePhoneLayout } from '../hooks/usePhoneLayout'
import './EmptyState.css'

export function EmptyState({ children, title, icon, action, className, role, fill = true }: {
  children: ReactNode
  /** The page's heading, for a page that has nothing else on it. */
  title?: string
  icon?: ReactNode
  action?: ReactNode
  /** Extra classes (a page's wide-screen look, for example the admin's dashed box). */
  className?: string
  role?: 'status' | 'alert'
  /** False: keep its own height on a phone too (a message inside a panel or a sheet). */
  fill?: boolean
}) {
  const box = useRef<HTMLDivElement>(null)
  const on = usePhoneLayout() && fill
  useLayoutEffect(() => (on && box.current ? fillRest(box.current) : undefined), [on])
  return (
    <div ref={box} className={['kow-empty', className].filter(Boolean).join(' ')} role={role}>
      {icon && <span className="kow-empty-icon" aria-hidden="true">{icon}</span>}
      {title && <h1 className="kow-empty-title">{title}</h1>}
      <p className="kow-empty-text">{children}</p>
      {action && <div className="kow-empty-action">{action}</div>}
    </div>
  )
}

/** Makes `node` as tall as the window has room for under and around the rest of the page, so the page is exactly as
    tall as the window (no scroll) and `node` takes the free part. It never shrinks below its own content. Returns the
    cleanup. */
function fillRest(node: HTMLElement): () => void {
  {
    let frame = 0
    // The box that scrolls: the nearest ancestor that scrolls (the admin's content column), else the page.
    let scroller: HTMLElement = document.documentElement
    for (let p = node.parentElement; p && p !== document.body; p = p.parentElement) {
      const y = getComputedStyle(p).overflowY
      if (y === 'auto' || y === 'scroll') { scroller = p; break }
    }
    const fit = () => {
      frame = 0
      node.style.minHeight = ''
      const natural = node.offsetHeight
      // What sits under the box down to the end of the scrolled content: the rest of each parent, then the scroller's
      // later children and its bottom padding.
      let below = 0
      let child: HTMLElement = node
      const top = scroller === document.documentElement ? document.body : scroller
      while (child.parentElement && child.parentElement !== top) {
        const parent = child.parentElement
        below += parent.getBoundingClientRect().bottom - child.getBoundingClientRect().bottom
        child = parent
      }
      const last = top.lastElementChild as HTMLElement | null
      if (last && last !== child) below += Math.max(0, last.getBoundingClientRect().bottom - child.getBoundingClientRect().bottom)
      below += parseFloat(getComputedStyle(top).paddingBottom) || 0
      const end = scroller === document.documentElement ? window.innerHeight : scroller.getBoundingClientRect().top + scroller.clientHeight
      const room = end - node.getBoundingClientRect().top - below
      if (room > natural) node.style.minHeight = `${Math.floor(room)}px`
    }
    const later = () => { if (!frame) frame = requestAnimationFrame(fit) }
    fit()
    window.addEventListener('resize', later)
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(later)
    if (node.parentElement) watch?.observe(node.parentElement)
    return () => {
      window.removeEventListener('resize', later)
      watch?.disconnect()
      cancelAnimationFrame(frame)
      node.style.minHeight = ''
    }
  }
}
