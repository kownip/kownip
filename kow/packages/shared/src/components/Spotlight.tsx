import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { CSSProperties, ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { useOverlayRoot } from './ModalLayer'
import './Spotlight.css'

const CARD = 320
const EDGE = 12
const ARROW = 22

interface Place {
  left: number
  top: number
  width: number
  side: 'above' | 'below'
  /** The arrow's distance from the card's left edge: under the target's centre, kept off the corners. */
  arrow: number
}

/** A spotlight on one element: the page falls into a soft vignette around it, and a tip-material card
    beside it says what it is, with an arrow pointing at it. The card sits below the target, or above when there is
    no room. Any key, a click on the dimmed page, or the button calls `onClose` (and focus goes back to where it was); Escape and Enter are swallowed so
    they close only the spotlight, not what is under it. A click inside it is marked `data-spotlight`, so a popover under it does not take it for a click outside. `target` must be stable (a `useCallback`): it finds the
    element to light, and returns null when there is nothing to light. The caller decides whether it shows. `mark` also gives the target the keyboard-focus outline while the tip shows. */
export function Spotlight({ target, label, title, children, action = 'Got it', overlay, mark = false, animateCard = true, onClose }: { target: () => HTMLElement | null; label: string; title: string; children: ReactNode; action?: string; overlay?: ReactNode; mark?: boolean; animateCard?: boolean; onClose: () => void }) {
  const [box, setBox] = useState<DOMRect>()
  const [place, setPlace] = useState<Place>()
  const card = useRef<HTMLDivElement>(null)
  // Inside a modal dialog (a Preview), the page outside it is inert: draw the spotlight in the dialog.
  const root = useOverlayRoot()
  useLayoutEffect(() => {
    const measure = () => setBox(target()?.getBoundingClientRect())
    measure()
    const settle = window.setTimeout(measure, 400) // a pane the target sits in may still be sliding in
    window.addEventListener('resize', measure)
    return () => { window.clearTimeout(settle); window.removeEventListener('resize', measure) }
  }, [target])
  useLayoutEffect(() => {
    if (!box) return
    const width = Math.min(CARD, window.innerWidth - EDGE * 2)
    const height = card.current?.offsetHeight ?? 0
    const centre = box.left + box.width / 2
    const left = Math.max(EDGE, Math.min(centre - width / 2, window.innerWidth - width - EDGE))
    const gap = 22
    const side = box.bottom + gap + height > window.innerHeight - EDGE && box.top - gap - height > EDGE ? 'above' : 'below'
    setPlace({ left, width, side, top: side === 'below' ? box.bottom + gap : box.top - gap - height, arrow: Math.max(ARROW, Math.min(centre - left, width - ARROW)) })
  }, [box])
  useEffect(() => {
    if (!mark) return
    const el = target()
    el?.setAttribute('data-spot-target', '')
    return () => el?.removeAttribute('data-spot-target')
  }, [mark, target])
  // Closing hands focus back to what had it (the search field, say), so typing carries on where it was.
  useEffect(() => {
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null
    return () => {
      const now = document.activeElement
      if (before?.isConnected && (!now || now === document.body || now.closest('.spot'))) before.focus({ preventScroll: true })
    }
  }, [])
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' || e.key === 'Enter') { e.preventDefault(); e.stopPropagation() }
      onClose()
    }
    document.addEventListener('keydown', onKey, true)
    return () => document.removeEventListener('keydown', onKey, true)
  }, [onClose])
  if (!box) return null
  const vars = { '--x': `${box.left + box.width / 2}px`, '--y': `${box.top + box.height / 2}px`, '--rx': `${box.width / 2 + 520}px`, '--ry': `${box.height / 2 + 380}px` } as CSSProperties
  return createPortal(
    <div className="spot" data-spotlight role="dialog" aria-label={label} style={vars}>
      <button type="button" className="spot-dim" tabIndex={-1} aria-label="Close tip" onClick={onClose} />
      {overlay}
      <div
        ref={card} className="spot-card" data-static={!animateCard || undefined} data-side={place?.side ?? 'below'}
        style={{ left: place?.left, top: place?.top ?? box.bottom + 22, width: place?.width ?? Math.min(CARD, window.innerWidth - EDGE * 2), visibility: place ? undefined : 'hidden', '--arrow': `${place?.arrow ?? ARROW}px` } as CSSProperties}
      >
        <span className="spot-shape" data-material="tip" aria-hidden="true"><i className="spot-arrow" /></span>
        <b>{title}</b>
        <p>{children}</p>
        <button type="button" className="btn primary" onClick={onClose}>{action}</button>
      </div>
    </div>,
    root,
  )
}
