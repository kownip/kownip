// The Lounge button and its panel: the rooms to join, or the room this user is in. In a room the header button grows into a
// pill that shows what the room plays.
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from 'react'
import { createPortal } from 'react-dom'
import { Avatar, Drawer, Glass, SlidersIcon, LoungeIcon, PauseIcon, usePhone, usePhoneLayout } from '@kow/shared'
import { useJoinNotice } from './LoungeBridge'
import { LoungePanel, SheetHeadContext, type SheetHead } from './LoungeViews'
import { useRoomTitle, Still } from './roomTitle'
import { findMe, markOf, needsAttention, sameId, shortTitle, titleParts } from './roster'
import type { Member, Room } from './protocol'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'
import './LoungeWidget.css'

/** `header` is the button beside the account menu (a pill in a room; a bottom sheet on a phone); `player` is the glass button
    in the player's tools row, whose panel opens upward inside the player so it stays visible in fullscreen. On a phone
    both open the bottom sheet. */
export function LoungeWidget({ variant = 'header' }: { variant?: 'header' | 'player' }) {
  const lounge = useLounge()
  const session = useLoungeSession()
  const phone = usePhone()
  const join = useJoinNotice()
  const [open, setOpen] = useState(false)
  const [at, setAt] = useState<CSSProperties>()
  const [host, setHost] = useState<Element | null>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLDivElement>(null)
  // On a phone the panel is the shared bottom sheet, also in the player (a modal dialog: it draws over the player, and
  // over a player in fullscreen).
  const phoneLayout = usePhoneLayout()
  const sheet = variant === 'header' ? phone : phoneLayout

  const members = lounge?.members ?? []
  const count = new Set(members.map((m) => String(m.user_id))).size
  const prompt = !!(lounge?.joinPrompt || lounge?.sharePrompt)
  const inRoom = !!lounge?.room
  const needsYou = inRoom && !!join.notice
  const label = inRoom ? `Lounge Room, ${count} ${count === 1 ? 'member' : 'members'}${prompt || needsYou ? ', needs you' : ''}` : session.entered ? 'Lounge Room, joining' : 'Lounge Rooms'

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
      // A menu opened from the panel (a settings value, a member's actions) is drawn outside it: a press there is not outside.
      if (trigger.current?.contains(el) || panel.current?.contains(el) || el.closest('.confirm-layer, [role="menu"]')) return
      setOpen(false)
    }
    const esc = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || document.querySelector('.confirm-layer, [role="menu"]')) return // Escape closes the menu first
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
  // The phone drawer's header: each view hands up its title, Back and Settings (LoungeViews, useSheetHead).
  const [head, setHead] = useState<SheetHead>({ title: 'Lounge Rooms' })
  const content = <LoungePanel onClose={close} variant={variant} />
  const pop = <div ref={panel} className="lg-pop" style={at}><Glass role="menu" className="lg-glass" aria-label="Lounge Room">{content}</Glass></div>
  const body = !open ? null : sheet
    ? (
      <Drawer variant="bottom" title={head.title} onClose={close} className="lg-drawer"
        back={head.back ? { label: 'Back', onBack: head.back } : undefined}
        actions={head.settings && <button type="button" className="icon-btn" aria-label="Settings" onClick={head.settings}><SlidersIcon /></button>}>
        <SheetHeadContext.Provider value={setHead}>{content}</SheetHeadContext.Provider>
      </Drawer>
    )
    : host && createPortal(pop, host)

  if (variant === 'player') {
    // In the player the button shows in a room and while joining.
    if (!lounge && !session.entered) return null
    return (
      <>
        <button ref={trigger} type="button" className="kow-glass kow-glass--control pl-btn lg-btn lg-btn--player" data-material="control" aria-label={label} aria-expanded={open} aria-haspopup="dialog"
          data-pulse={prompt || needsYou || undefined} onClick={() => setOpen(!open)}>
          <LoungeIcon />
          {inRoom && count > 0 && <span className="lg-badge" aria-hidden="true">{count}</span>}
        </button>
        {body}
      </>
    )
  }
  return (
    <>
      <Pill trigger={trigger} label={label} open={open} prompt={prompt} onToggle={() => setOpen(!open)} />
      {needsYou && !join.notice!.dismissed && !open && <JoinNoticeCard anchor={trigger} />}
      {body}
    </>
  )
}

/* ---- the pill ---- */

type PillState = 'out' | 'idle' | 'playing' | 'paused'

const pillState = (room: Room | null | undefined): PillState => !room ? 'out' : room.item_id === null ? 'idle' : room.phase === 'playing' ? 'playing' : 'paused'

/** One entry per user, the connected device first: the people in the room, without this user. */
function others(members: Member[], meId: Member['id'] | null): Member[] {
  const me = findMe(members, meId)
  const seen = new Map<string, Member>()
  for (const m of members) {
    if (me && sameId(m.user_id, me.user_id)) continue
    const had = seen.get(String(m.user_id))
    if (!had || (!had.connected && m.connected)) seen.set(String(m.user_id), m)
  }
  return [...seen.values()]
}

/** The width of `inner`, followed as it changes, so the pill can ease to it. Null before the first measure. */
function useWidth(inner: RefObject<HTMLElement | null>): number | null {
  const [w, setW] = useState<number | null>(null)
  useLayoutEffect(() => {
    const el = inner.current
    if (!el) return
    const read = () => setW(el.offsetWidth || null)
    read()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(read)
    ro.observe(el)
    return () => ro.disconnect()
  }, [inner])
  return w
}

/** How far the text overflows its box, in px; 0 when it fits. Measured again when the text or the box changes. */
function useOverflow(box: RefObject<HTMLElement | null>, text: RefObject<HTMLElement | null>, key: string): number {
  const [over, setOver] = useState(0)
  useLayoutEffect(() => {
    const b = box.current
    const t = text.current
    if (!b || !t) return
    const read = () => {
      const cs = getComputedStyle(b)
      const room = b.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0)
      setOver(Math.max(0, Math.ceil(t.offsetWidth - room)))
    }
    read()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(read)
    ro.observe(b)
    return () => ro.disconnect()
  }, [box, text, key])
  return over
}

function Pill({ trigger, label, open, prompt, onToggle }: { trigger: RefObject<HTMLButtonElement | null>; label: string; open: boolean; prompt: boolean; onToggle: () => void }) {
  const lounge = useLounge()
  const join = useJoinNotice()
  const title = useRoomTitle()
  const room = lounge?.room
  const state = pillState(room)
  const needsYou = !!room && !!join.notice
  const inner = useRef<HTMLSpanElement>(null)
  const box = useRef<HTMLSpanElement>(null)
  const marq = useRef<HTMLSpanElement>(null)
  const width = useWidth(inner)

  const text = !room ? '' : needsYou ? `${join.notice!.by} started ${noticeTitle(join.notice!.title)}`
    : state === 'idle' ? room.name : title.parts ? shortTitle(title.parts) : ''
  const measured = useOverflow(box, marq, text)
  const over = room && text ? measured : 0
  const people = room ? others(lounge!.members, lounge!.memberId) : []
  const shown = people.slice(0, 2)
  const style = { width: width ?? undefined, '--lg-shift': `${-over}px`, '--lg-marquee-n': Math.max(6, Math.round(over / 10)) } as CSSProperties

  return (
    <span className="lg-pill" data-state={state} data-needs={needsYou || undefined} data-marquee={over > 0 || undefined} style={style}>
      <span ref={inner} className="lg-pill-in">
        <button ref={trigger} type="button" className="icon-btn hm-round lg-btn" aria-label={label} aria-expanded={open} aria-haspopup="dialog"
          title={room && text ? text : undefined} data-pulse={prompt || undefined} onClick={onToggle}>
          {!room ? <span key="out" className="lg-fade"><LoungeIcon /></span> : (
            <>
              <Still key={`still-${String(room.item_id)}`} srcs={state === 'idle' ? undefined : title.info?.stills} className="lg-still lg-fade" />
              <span key={`state-${state}`} className="lg-status lg-fade" aria-hidden="true">
                {state === 'playing' ? <span className="lg-bars"><i /><i /><i /></span> : state === 'paused' ? <PauseIcon /> : null}
              </span>
              <span ref={box} className="lg-txt">
                <span ref={marq} key={text} className="lg-marq lg-fade">{text}</span>
              </span>
              {shown.length > 0 && (
                <span className="lg-avs" aria-hidden="true">
                  {shown.map((m) => <span key={String(m.user_id)} className="lg-av" data-ring={needsAttention(markOf(m, room)) || undefined}><Avatar name={m.name} /></span>)}
                  {people.length > 2 && <span className="lg-more">+{people.length - 2}</span>}
                </span>
              )}
            </>
          )}
        </button>
        {needsYou && <button type="button" className="btn primary lg-pill-join lg-fade" onClick={join.join}>Join</button>}
      </span>
    </span>
  )
}

/** "SPY x FAMILY · S1 E4" for an episode, the title for a movie. */
const noticeTitle = (title: string): string => shortTitle(titleParts(title))

/** The join notice, dropped down from the pill. It stays until it is answered or a newer title replaces it. */
function JoinNoticeCard({ anchor }: { anchor: RefObject<HTMLButtonElement | null> }) {
  const join = useJoinNotice()
  const n = join.notice!
  const [at, setAt] = useState<CSSProperties>()
  useLayoutEffect(() => {
    const place = () => {
      const r = anchor.current?.getBoundingClientRect()
      if (!r) return
      setAt({ right: Math.max(12, innerWidth - r.right), top: r.bottom + 8 })
    }
    place()
    window.addEventListener('resize', place)
    return () => window.removeEventListener('resize', place)
  }, [anchor])
  return createPortal(
    <div className="lg-notice" style={at} key={n.item}>
      <div className="kow-glass kow-glass--toast lg-notice-glass" data-material="toast" role="region" aria-label="Lounge Room">
        <p className="lg-notice-text" role="status"><b>{n.by}</b> started <b>{noticeTitle(n.title)}</b></p>
        <div className="lg-actions">
          <button type="button" className="btn primary" onClick={join.join}>Join</button>
          <button type="button" className="btn" onClick={join.later}>Not now</button>
        </div>
      </div>
    </div>,
    document.body,
  )
}
