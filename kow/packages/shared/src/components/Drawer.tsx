import { useEffect, useId, useRef, useState, type ReactNode, type Ref, type RefObject, type UIEvent } from 'react'
import { createPortal } from 'react-dom'
import { BackIcon, CloseIcon } from '../icons'
import { ModalLayer, useOverlayRoot } from './ModalLayer'
import { useScrollLock } from '../hooks/useScrollLock'
import { afterTransition } from '../motion/afterTransition'
import { swallowNextClick } from '../gesture/swallowNextClick'
import './Drawer.css'

/** How far (px) a finger may move on the backdrop and still count as a tap. */
const TAP_SLOP = 6

interface DrawerProps {
  title: string
  onClose: () => void
  children: ReactNode
  className?: string
  /** "side" (the default) is a panel on the right; "modal" is a wide panel in the middle of the window; "bottom" is a
      phone sheet that rises from the bottom edge, under a grab bar and an iOS-style header: the close X (or `back`) on
      the left, the title in the middle, `actions` on the right. It closes when it is dragged down: by its grab bar, its
      header, an element marked `data-drawer-grab`, or its body while the body is scrolled to the top. */
  variant?: 'side' | 'modal' | 'bottom'
  /** A short line under the title that says what the panel is for (side and modal panels). It also describes the
      dialog to a screen reader. */
  description?: ReactNode
  /** Buttons pinned under the scrolling body (for example Cancel and Save). */
  footer?: ReactNode
  /** A back arrow in place of the X (a view inside the drawer goes back to the one before). The bottom sheet shows it on
      the left of its header; the side and modal panels show it before the title. Escape and the backdrop still call
      `onClose`: a caller that shows a view passes an `onClose` that goes back. */
  back?: { label: string; onBack: () => void }
  /** What Escape (and the Android back gesture) does in place of `onClose`: go back one view. The X, the backdrop and a drag
      down still close. */
  onEscape?: () => void
  /** The view's actions in the header: at the right of a bottom sheet's header (the Watch Party room's Settings), before the
      close X of a side or modal panel (the episode details' Previous and Next). */
  actions?: ReactNode
  /** "float" draws no header row: the content runs to the top edge (a picture) and the controls float over it. A bottom
      sheet gets a grab pill and a round X at its top left (a title page in a sheet); a side or modal panel gets its
      `actions` and a round X at its top right (the episode details). The title stays the dialog's name. */
  head?: 'row' | 'float'
  /** False: the sheet is in place at once, with no slide in (a picture that grows into it supplies the motion). */
  enter?: boolean
  /** The panel and its backdrop fade in, and fade out before `onClose` is called. Only for a caller whose `onClose`
      always closes: one that refuses (it asks about unsaved changes) would leave the panel invisible. */
  fade?: boolean
  /** Called with the scrolling body, for content that follows its scroll. */
  bodyRef?: Ref<HTMLDivElement>
}

/** A glass panel on the right, or with `variant="modal"` a wide one in the middle. It is a native modal dialog: the page
    behind is inert and focus stays inside. Escape and the backdrop close it; focus goes in on open and back to whatever
    opened it on close. */
export function Drawer({ title, onClose: onClosed, children, className, variant = 'side', description, footer, back, onEscape, actions, head: headKind = 'row', enter = true, fade = false, bodyRef }: DrawerProps) {
  const panel = useRef<HTMLDivElement>(null)
  const press = useRef<{ x: number; y: number; moved: boolean } | null>(null)
  const [leaving, setLeaving] = useState(false)
  const onClose = fade ? () => setLeaving(true) : onClosed
  const closed = useRef(onClosed)
  useEffect(() => { closed.current = onClosed })
  useEffect(() => {
    if (leaving && panel.current) return afterTransition(panel.current, 'opacity', () => closed.current())
  }, [leaving])
  const titleId = useId()
  const descId = useId()
  const sub = description && variant !== 'bottom' ? <p id={descId} className="drawer-sub">{description}</p> : null
  const root = useOverlayRoot()
  useSheetDrag(panel, onClose, variant === 'bottom')
  // The page behind a bottom sheet or a modal does not scroll while it is open (nested ones count).
  useScrollLock(variant !== 'side')
  // A hairline under the title row once the body scrolls.
  const head = useRef<HTMLElement>(null)
  const onBodyScroll = (event: UIEvent<HTMLDivElement>) => head.current?.toggleAttribute('data-scrolled', event.currentTarget.scrollTop > 0)

  return createPortal(
    <ModalLayer
      className={`drawer-layer${fade ? ' drawer-fade' : ''}${leaving ? ' drawer-leaving' : ''}`}
      labelledBy={titleId}
      describedBy={sub ? descId : undefined}
      onClose={onEscape ?? onClose}
      initialFocus={() => panel.current?.querySelector<HTMLElement>('[data-autofocus]') ?? panel.current}
    >
      {/* The backdrop is a pointer shortcut; Escape and the close button are the keyboard paths. */}
      {/* Only a tap that starts and ends on it closes: a drag (one that moved, or that began on the sheet) does not. */}
      <div className="drawer-backdrop" aria-hidden="true"
        onPointerDown={(e) => { press.current = { x: e.clientX, y: e.clientY, moved: false } }}
        onPointerMove={(e) => { const p = press.current; if (p && Math.hypot(e.clientX - p.x, e.clientY - p.y) > TAP_SLOP) p.moved = true }}
        onClick={() => { const p = press.current; press.current = null; if (p && !p.moved) onClose() }} />
      <div
        ref={panel}
        className={`drawer list-page${variant === 'modal' ? ' drawer-modal' : ''}${variant === 'bottom' ? ' drawer-bottom' : ''}${headKind === 'float' ? ' drawer-float' : ''}${className ? ` ${className}` : ''}`}
        data-enter={enter ? undefined : 'none'}
        tabIndex={-1}
        data-material="sheet"
      >
        {variant === 'bottom' && <div className="drawer-grab" aria-hidden="true"><i /></div>}
        {variant === 'bottom' && headKind === 'float' ? (
          <header ref={head} className="drawer-head--float">
            <button type="button" className="icon-btn drawer-close drawer-float-x" data-material="control" aria-label="Close" onClick={onClose}><CloseIcon /></button>
            <h1 id={titleId} className="sr">{title}</h1>
          </header>
        ) : variant === 'bottom' ? (
          <header ref={head} className="drawer-head drawer-head--sheet">
            <span className="drawer-head-side">
              {back
                ? <button type="button" className="icon-btn drawer-back" aria-label={back.label} onClick={back.onBack}><BackIcon /></button>
                : <button type="button" className="icon-btn drawer-close" aria-label="Close" onClick={onClose}><CloseIcon /></button>}
            </span>
            <h1 id={titleId} className="drawer-title">{title}</h1>
            <span className="drawer-head-side drawer-head-end">{actions}</span>
          </header>
        ) : headKind === 'float' ? (
          <header ref={head} className="drawer-head--float drawer-head--float-end">
            <h1 id={titleId} className="sr">{title}</h1>
            {actions}
            <button type="button" className="icon-btn drawer-close drawer-float-x" data-material="control" aria-label="Close" onClick={onClose}><CloseIcon /></button>
          </header>
        ) : back ? (
          <header ref={head} className="drawer-head drawer-head--back">
            <button type="button" className="icon-btn drawer-back" aria-label={back.label} onClick={back.onBack}><BackIcon /></button>
            <div className="drawer-heading"><h1 id={titleId} className="drawer-title">{title}</h1>{sub}</div>
          </header>
        ) : (
          <header ref={head} className="drawer-head">
            <div className="drawer-heading"><h1 id={titleId} className="drawer-title">{title}</h1>{sub}</div>
            <span className="drawer-head-end">
              {actions}
              <button type="button" className="icon-btn drawer-close" aria-label="Close" onClick={onClose}>
                <CloseIcon />
              </button>
            </span>
          </header>
        )}
        <div ref={bodyRef} className="drawer-body" onScroll={onBodyScroll}>{children}</div>
        {footer && <footer className="drawer-foot">{footer}</footer>}
      </div>
    </ModalLayer>,
    root,
  )
}

/** Past this share of its height a drag down closes the sheet. */
export const SHEET_CLOSE_SHARE = 0.3
/** A release faster than this (px per ms, downwards) closes the sheet, however short the drag. */
export const SHEET_CLOSE_VELOCITY = 0.5
/** How far a finger moves before the sheet decides whether it is a drag or a scroll (px). */
const SHEET_SLOP = 6

/** Whether a drag down by `dy` px, let go at `velocity` px/ms, closes a sheet `height` px tall. Otherwise it springs
    back. */
export function sheetCloses(dy: number, height: number, velocity: number): boolean {
  if (dy <= 0) return false
  return dy >= height * SHEET_CLOSE_SHARE || (dy >= 12 && velocity >= SHEET_CLOSE_VELOCITY)
}

/** Whether a drag that starts here moves the sheet: always from the grab bar (or `[data-drawer-grab]`), and from the
    body only downwards while the body is scrolled to its top, so a body that is scrolled down keeps scrolling. */
export function sheetTakesDrag(fromGrab: boolean, bodyTop: number, dy: number): boolean {
  return fromGrab || (bodyTop <= 0 && dy > 0)
}

/** The bottom sheet's drag. The sheet follows the finger down (an upward pull is damped); a release past 30% of its height
    or on a fast flick slides it out and closes it, otherwise it springs back. Under reduced motion it does not slide out: it closes
    at once. */
function useSheetDrag(panel: RefObject<HTMLDivElement | null>, onClose: () => void, on: boolean) {
  const close = useRef(onClose)
  useEffect(() => { close.current = onClose })
  useEffect(() => {
    const el = panel.current
    if (!el || !on) return
    let start: { y: number; grab: boolean; top: number } | null = null
    let taking: boolean | null = null
    let last = { y: 0, t: 0 }
    let v = 0
    let cancelSwallow = () => {}
    let cancelClose = () => {}
    const body = () => el.querySelector<HTMLElement>('.drawer-body')
    const set = (dy: number | null) => {
      if (dy === null) { el.style.removeProperty('--sheet-drag'); el.removeAttribute('data-dragging'); return }
      el.setAttribute('data-dragging', '')
      el.style.setProperty('--sheet-drag', `${dy > 0 ? dy : dy / 4}px`)
    }
    const begin = (y: number, target: EventTarget | null, t: number) => {
      start = { y, grab: target instanceof Element && !!target.closest('.drawer-grab, .drawer-head, [data-drawer-grab]'), top: body()?.scrollTop ?? 0 }
      taking = null
      last = { y, t }
      v = 0
    }
    const move = (y: number, t: number): boolean => {
      if (!start) return false
      const dy = y - start.y
      if (taking === null) {
        if (Math.abs(dy) < SHEET_SLOP) return false
        taking = sheetTakesDrag(start.grab, Math.min(start.top, body()?.scrollTop ?? 0), dy)
      }
      if (!taking) return false
      if (t > last.t) v = 0.8 * ((y - last.y) / (t - last.t)) + 0.2 * v
      last = { y, t }
      set(dy)
      return true
    }
    const end = (y: number, t: number, cancelled = false) => {
      const s = start
      const took = taking
      start = null
      taking = null
      if (!s || !took) return
      cancelSwallow = swallowNextClick(el)
      const dy = y - s.y
      const still = t - last.t > 80
      if (cancelled || !sheetCloses(dy, el.offsetHeight, still ? 0 : v)) { set(null); return }
      el.removeAttribute('data-dragging')
      el.setAttribute('data-closing', '')
      cancelClose()
      cancelClose = afterTransition(el, 'transform', () => close.current())
    }
    // Touch: native listeners, so a drag the sheet takes can stop the body from scrolling (preventDefault).
    const touchStart = (e: TouchEvent) => { if (e.touches.length === 1) begin(e.touches[0]!.clientY, e.target, e.timeStamp); else start = null }
    const touchMove = (e: TouchEvent) => { const p = e.touches[0]; if (p && move(p.clientY, e.timeStamp) && e.cancelable) e.preventDefault() }
    const touchEnd = (e: TouchEvent) => { const p = e.changedTouches[0]; end(p?.clientY ?? last.y, e.timeStamp, e.type === 'touchcancel') }
    // A mouse drags by the grab bar only.
    const down = (e: PointerEvent) => {
      if (e.pointerType !== 'mouse' || e.button !== 0 || !(e.target instanceof Element) || !e.target.closest('.drawer-grab, .drawer-head, [data-drawer-grab]') || e.target.closest('button')) return
      begin(e.clientY, e.target, e.timeStamp)
      el.setPointerCapture?.(e.pointerId)
    }
    const pmove = (e: PointerEvent) => { if (e.pointerType === 'mouse') move(e.clientY, e.timeStamp) }
    const up = (e: PointerEvent) => { if (e.pointerType === 'mouse') end(e.clientY, e.timeStamp, e.type === 'pointercancel') }
    el.addEventListener('touchstart', touchStart, { passive: true })
    el.addEventListener('touchmove', touchMove, { passive: false })
    el.addEventListener('touchend', touchEnd)
    el.addEventListener('touchcancel', touchEnd)
    el.addEventListener('pointerdown', down)
    el.addEventListener('pointermove', pmove)
    el.addEventListener('pointerup', up)
    el.addEventListener('pointercancel', up)
    return () => {
      el.removeEventListener('touchstart', touchStart)
      el.removeEventListener('touchmove', touchMove)
      el.removeEventListener('touchend', touchEnd)
      el.removeEventListener('touchcancel', touchEnd)
      el.removeEventListener('pointerdown', down)
      el.removeEventListener('pointermove', pmove)
      el.removeEventListener('pointerup', up)
      el.removeEventListener('pointercancel', up)
      cancelSwallow()
      cancelClose()
    }
  }, [panel, on])
}
