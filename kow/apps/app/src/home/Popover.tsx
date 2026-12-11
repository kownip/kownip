import { useEffect, useEffectEvent, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { createPortal } from 'react-dom'

interface PopoverProps {
  /** Renders the trigger; call `toggle` from its click. */
  trigger: (o: { toggle: () => void; open: boolean }) => ReactNode
  /** The panel content; `close` shuts the popover. */
  children: (close: () => void) => ReactNode
  /** Which edge of the trigger the panel lines up with. */
  align?: 'start' | 'end'
  /** Where the panel goes: under the trigger, or floating over the page (`screen`: centred near the top of the
      viewport, outside the header, so the panel can be dragged about with `panelStyle`). */
  anchor?: 'trigger' | 'screen'
  /** Extra style for the panel, e.g. the custom properties that move a `screen` panel. */
  panelStyle?: CSSProperties
  /** Close when keyboard focus leaves the trigger and panel. */
  keyboardNavigation?: boolean
  /** Control whether the panel is open from outside (e.g. a keyboard shortcut). Leave unset and it keeps its own state. */
  open?: boolean
  onOpenChange?: (open: boolean) => void
}

/** A trigger and the panel under it. It closes on a click outside or Escape; the panel is whatever
    the skin's Pane is, passed in as children. */
export function Popover({ trigger, children, align = 'start', anchor = 'trigger', panelStyle, keyboardNavigation, open: controlled, onOpenChange }: PopoverProps) {
  const [own, setOwn] = useState(false)
  const open = controlled ?? own
  const setOpen = (next: boolean) => { setOwn(next); onOpenChange?.(next) }
  const dismiss = useEffectEvent(() => setOpen(false)) // for the effects below, which must not re-subscribe on every render
  const wrap = useRef<HTMLDivElement>(null)
  const panel = useRef<HTMLDivElement>(null)

  useEffect(() => {
    if (!open) return
    const away = (e: PointerEvent) => { const at = e.target as Element; if (!wrap.current?.contains(at) && !panel.current?.contains(at) && !at.closest?.('[data-spotlight]')) dismiss() } // a spotlight over the panel is part of it
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape') dismiss() }
    document.addEventListener('pointerdown', away)
    document.addEventListener('keydown', esc)
    return () => {
      document.removeEventListener('pointerdown', away)
      document.removeEventListener('keydown', esc)
    }
  }, [open])

  const body = open && (
    <div ref={panel} className={`hm-pop-panel hm-pop-panel--${anchor === 'screen' ? 'screen' : align}`} style={panelStyle}>{children(() => setOpen(false))}</div>
  )
  return (
    <div className="hm-pop" ref={wrap} onBlur={(event) => {
      if (!keyboardNavigation || !open) return
      const next = event.relatedTarget as Node | null
      if (!next || (!wrap.current?.contains(next) && !panel.current?.contains(next))) setOpen(false)
    }}>
      {trigger({ toggle: () => setOpen(!open), open })}
      {anchor === 'screen' ? body && createPortal(body, document.body) : body}
    </div>
  )
}
