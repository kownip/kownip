import { useEffect, useRef, useState, type ReactNode } from 'react'
import { inTriangle, type Point } from './heroIntent'

interface PopoverProps {
  /** Renders the trigger; call `toggle` from its click. */
  trigger: (o: { toggle: () => void; open: boolean }) => ReactNode
  /** The panel content; `close` shuts the popover. */
  children: (close: () => void) => ReactNode
  /** Which edge of the trigger the panel lines up with. */
  align?: 'start' | 'end'
  /** Hang the panel from the nearest positioned ancestor (the header) instead of the trigger, for a wide panel. */
  anchor?: 'trigger' | 'ancestor'
  /** Open as soon as a mouse is over the trigger. It stays open while the pointer is on its way to the panel (the
      "safe triangle"), and once something in it has been clicked or typed into; clicking and the keyboard still work. */
  hover?: boolean
}

/** A trigger and the panel under it. It closes on a click outside or Escape; the panel is whatever
    the skin's Pane is, passed in as children. */
/** The longest a pointer may take, heading for the panel, before the popover closes anyway (ms). */
const GRACE = 600

export function Popover({ trigger, children, align = 'start', anchor = 'trigger', hover }: PopoverProps) {
  const [open, setOpen] = useState(false)
  const wrap = useRef<HTMLDivElement>(null)
  const trail = useRef<Point[]>([])
  const timer = useRef(0)
  const engaged = useRef(false) // the user clicked or typed inside, so leaving does not close it

  useEffect(() => {
    if (!open) return
    const away = (e: PointerEvent) => { if (!wrap.current?.contains(e.target as Node)) setOpen(false) }
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape') setOpen(false) }
    document.addEventListener('pointerdown', away)
    document.addEventListener('keydown', esc)
    return () => {
      document.removeEventListener('pointerdown', away)
      document.removeEventListener('keydown', esc)
    }
  }, [open])

  // While a hover popover is open, remember where the pointer has been, to tell where it is heading.
  useEffect(() => {
    if (!hover || !open) return
    const move = (e: PointerEvent) => { trail.current = [...trail.current.slice(-4), { x: e.clientX, y: e.clientY }] }
    document.addEventListener('pointermove', move, { passive: true })
    return () => { document.removeEventListener('pointermove', move); trail.current = [] }
  }, [hover, open])
  useEffect(() => () => window.clearTimeout(timer.current), [])
  useEffect(() => { if (!open) engaged.current = false }, [open])

  const enter = (e: React.PointerEvent) => {
    if (!hover || e.pointerType !== 'mouse') return
    window.clearTimeout(timer.current)
    setOpen(true)
  }
  const leave = (e: React.PointerEvent) => {
    if (!hover || e.pointerType !== 'mouse') return
    const until = performance.now() + GRACE
    const check = () => {
      if (engaged.current) return
      const panel = wrap.current?.querySelector('.hm-pop-panel')?.getBoundingClientRect()
      const apex = trail.current[0]
      const at = trail.current[trail.current.length - 1]
      const toward = panel && apex && at && inTriangle(apex, { x: panel.left, y: panel.top }, { x: panel.right, y: panel.top }, at)
      if (toward && performance.now() < until) timer.current = window.setTimeout(check, 100)
      else setOpen(false)
    }
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(check, 120)
  }

  return (
    <div className={`hm-pop${anchor === 'ancestor' ? ' hm-pop--free' : ''}`} ref={wrap} onPointerEnter={enter} onPointerLeave={leave} onPointerDownCapture={() => { engaged.current = true }} onInputCapture={() => { engaged.current = true }}>
      {trigger({ toggle: () => setOpen((o) => (hover ? true : !o)), open })}
      {open && <div className={`hm-pop-panel hm-pop-panel--${align}`}>{children(() => setOpen(false))}</div>}
    </div>
  )
}
