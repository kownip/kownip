// The Lounge button and its panel: the rooms to join, or the room this user is in.
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { createPortal } from 'react-dom'
import { Drawer, Glass, LoungeIcon, usePhone } from '@kow/shared'
import { LoungePanel } from './LoungeViews'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'
import './LoungeWidget.css'

/** `header` is the round button beside the account menu (a bottom sheet on a phone); `player` is the glass button in the player's
    tools row, whose panel opens upward inside the player so it stays visible in fullscreen. */
export function LoungeWidget({ variant = 'header' }: { variant?: 'header' | 'player' }) {
  const lounge = useLounge()
  const session = useLoungeSession()
  const phone = usePhone()
  const [open, setOpen] = useState(false)
  const [at, setAt] = useState<CSSProperties>()
  const [host, setHost] = useState<Element | null>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLDivElement>(null)
  const sheet = phone && variant === 'header'

  const members = lounge?.members ?? []
  const count = new Set(members.map((m) => String(m.user_id))).size
  const prompt = !!(lounge?.joinPrompt || lounge?.sharePrompt)
  const inRoom = !!lounge?.room
  const label = inRoom ? `Lounge Room, ${count} ${count === 1 ? 'member' : 'members'}${prompt ? ', needs you' : ''}` : session.entered ? 'Lounge Room, joining' : 'Lounge Rooms'

  // The panel sits under (or, in the player, over) the button, measured when it opens and when the window changes.
  useLayoutEffect(() => {
    if (!open || sheet) return
    const place = () => {
      const r = trigger.current?.getBoundingClientRect()
      if (!r) return
      // In the player the panel goes into the player's root, not into the zoomed tools row (a zoomed ancestor would scale its
      // offsets), and the root is what goes fullscreen, so the panel stays visible there.
      // Right-aligned to the button, but never past the left edge: the panel is as wide as .lg-pop allows.
      const edge = Math.min(Math.max(12, innerWidth - r.right), innerWidth - Math.min(380, innerWidth - 24) - 12)
      setHost(variant === 'player' ? trigger.current?.closest('.pl') ?? document.body : document.body)
      setAt(variant === 'player' ? { right: edge, bottom: innerHeight - r.top + 8 } : { right: edge, top: r.bottom + 8 })
    }
    place()
    window.addEventListener('resize', place)
    return () => window.removeEventListener('resize', place)
  }, [open, sheet, variant])

  useEffect(() => {
    if (!open || sheet) return
    const away = (e: PointerEvent) => {
      const el = e.target as Element
      if (trigger.current?.contains(el) || panel.current?.contains(el) || el.closest('.confirm-layer')) return
      setOpen(false)
    }
    const esc = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || document.querySelector('.confirm-layer')) return
      e.stopPropagation()
      setOpen(false)
      trigger.current?.focus()
    }
    document.addEventListener('pointerdown', away)
    document.addEventListener('keydown', esc, true)
    return () => {
      document.removeEventListener('pointerdown', away)
      document.removeEventListener('keydown', esc, true)
    }
  }, [open, sheet])

  const close = () => setOpen(false)
  const button = variant === 'player'
    ? 'kow-glass kow-glass--control pl-btn lg-btn lg-btn--player'
    : 'icon-btn hm-round lg-btn'
  const content = <LoungePanel onClose={close} variant={variant} />
  const pop = <div ref={panel} className="lg-pop" style={at}><Glass role="menu" className="lg-glass" aria-label="Lounge Room">{content}</Glass></div>
  const body = !open ? null : sheet
    ? <Drawer title="Lounge" onClose={close} className="lg-drawer">{content}</Drawer>
    : host && createPortal(pop, host)
  return (
    <>
      <button ref={trigger} type="button" className={button} data-material={variant === 'player' ? 'control' : undefined} aria-label={label} aria-expanded={open} aria-haspopup="dialog"
        data-pulse={prompt || undefined} onClick={() => setOpen(!open)}>
        <LoungeIcon />
        {inRoom && count > 0 && <span className="lg-badge" aria-hidden="true">{count}</span>}
      </button>
      {body}
    </>
  )
}
