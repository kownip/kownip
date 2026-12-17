// The Watch Together button and its panel: the rooms to join, or the room this user is in. In a room the header button grows into a
// pill that shows what the room plays.
import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from 'react'
import { createPortal } from 'react-dom'
import { Avatar, ChevronIcon, Drawer, Glass, SlidersIcon, WatchTogetherIcon, PauseIcon, usePhone, usePhoneLayout } from '@kow/shared'
import { useJoinNotice } from './WatchTogetherBridge'
import { readHeroScale } from '../cardSize'
import { WatchTogetherPanel } from './WatchTogetherViews'
import { MemberFaces } from './PlayerWatchTogether'
import { SheetHeadContext, type SheetHead } from './views/sheetHead'
import { useRoomTitle, Still } from './roomTitle'
import { findMe, markOf, needsAttention, onePerUser, sameId, shortTitle, titleParts } from './roster'
import type { Member, Room } from './protocol'
import { useWatchTogetherEnabled } from './enabled'
import { useWatchTogetherSession } from './session'
import { useWatchTogether } from './useWatchTogether'
import './WatchTogetherWidget.css'

/** `header` is the button beside the account menu (a pill in a room; a bottom sheet on a phone); `player` is the glass pill
    in the player's top bar, whose panel opens downward inside the player so it stays visible in fullscreen. On a phone
    both open the bottom sheet. Nothing while this user has Watch Together off (enabled.ts). */
export function WatchTogetherWidget({ variant = 'header', onOpenChange }: { variant?: 'header' | 'player'; onOpenChange?: (open: boolean) => void }) {
  return useWatchTogetherEnabled() ? <Widget variant={variant} onOpenChange={onOpenChange} /> : null
}

function Widget({ variant, onOpenChange }: { variant: 'header' | 'player'; onOpenChange?: (open: boolean) => void }) {
  const watchTogether = useWatchTogether()
  const session = useWatchTogetherSession()
  const phone = usePhone()
  const join = useJoinNotice()
  const [open, setOpen] = useState(false)
  const openChanged = useEffectEvent((next: boolean) => { onOpenChange?.(next) })
  useEffect(() => { openChanged(open) }, [open])
  const [at, setAt] = useState<CSSProperties>()
  const [host, setHost] = useState<Element | null>(null)
  const trigger = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLDivElement>(null)
  // On a phone the panel is the shared bottom sheet, also in the player (a modal dialog: it draws over the player, and
  // over a player in fullscreen).
  const phoneLayout = usePhoneLayout()
  const sheet = variant === 'header' ? phone : phoneLayout

  const members = watchTogether?.members ?? []
  const count = new Set(members.map((m) => String(m.user_id))).size
  const prompt = !!(watchTogether?.joinPrompt || watchTogether?.sharePrompt)
  const inRoom = !!watchTogether?.room
  const needsYou = inRoom && !!join.notice
  const label = inRoom ? `Watch Together, ${count} ${count === 1 ? 'member' : 'members'}${prompt || needsYou ? ', needs you' : ''}` : session.entered ? 'Watch Together, joining' : 'Watch Together'

  // The panel sits under (or, in the player, over) the button, measured when it opens and when the window changes.
  useLayoutEffect(() => {
    if (!open || sheet) return
    const place = () => {
      const r = trigger.current?.getBoundingClientRect()
      if (!r) return
      // In the player the panel goes into the player's root, not into the zoomed tools row (a zoomed ancestor would scale its
      // offsets), and the root is what goes fullscreen, so the panel stays visible there.
      // Right-aligned to the button, but never past the left edge: the panel is as wide as .wt-pop allows.
      // The panel is 380px at the window's scale (WatchTogetherWidget.css); the player's panel keeps 380px.
      const width = 380 * (variant === 'player' ? 1 : readHeroScale())
      const edge = Math.min(Math.max(12, innerWidth - r.right), innerWidth - Math.min(width, innerWidth - 24) - 12)
      setHost(variant === 'player' ? trigger.current?.closest('.pl') ?? document.body : document.body)
      setAt({ right: edge, top: r.bottom + 8 })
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
      if ((e.target as Element | null)?.closest?.('[data-own-escape]')) return // a field that uses Escape to cancel (Join with code)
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
  // The phone drawer's header: each view hands up its title, Back and Settings (WatchTogetherViews, useSheetHead).
  const [head, setHead] = useState<SheetHead>({ title: 'Watch Together' })
  const content = <WatchTogetherPanel onClose={close} variant={variant} />
  const pop = <div ref={panel} className="wt-pop" style={at}><Glass role="menu" className="wt-glass" aria-label="Watch Together">{content}</Glass></div>
  const body = !open ? null : sheet
    ? (
      <Drawer variant="bottom" title={head.title} onClose={close} className="wt-drawer"
        back={head.back ? { label: 'Back', onBack: head.back } : undefined}
        actions={head.settings && <button type="button" className="icon-btn" aria-label="Settings" onClick={head.settings}><SlidersIcon /></button>}>
        <SheetHeadContext.Provider value={setHead}>{content}</SheetHeadContext.Provider>
      </Drawer>
    )
    : host && createPortal(pop, host)

  if (variant === 'player') {
    // In the player the pill shows member faces in a room, and the round Watch Together icon button otherwise.
    const room = watchTogether?.room
    const playing = room?.phase === 'playing'
    return (
      <>
        {room ? (
          <button ref={trigger} type="button" className="kow-glass kow-glass--control pl-btn wt-btn wt-btn--player wt-player-pill"
            data-material="control" data-needs={prompt || needsYou || undefined} aria-label={label} title={label}
            aria-expanded={open} aria-haspopup="dialog" data-pulse={prompt || needsYou || undefined} onClick={() => setOpen(!open)}>
            <MemberFaces members={watchTogether.members} room={room} />
            {playing && <span className="wt-bars" aria-hidden="true"><i /><i /><i /></span>}
            <ChevronIcon className="wt-player-chev" />
          </button>
        ) : (
          <button ref={trigger} type="button" className="kow-glass kow-glass--control pl-btn wt-btn wt-btn--player" data-material="control"
            aria-label={label} title={label} aria-expanded={open} aria-haspopup="dialog"
            data-pulse={prompt || needsYou || undefined} onClick={() => setOpen(!open)}>
            <WatchTogetherIcon />
          </button>
        )}
        {body}
      </>
    )
  }
  return (
    <>
      <Pill trigger={trigger} label={label} open={open} prompt={prompt} onToggle={() => setOpen(!open)} />
      {body}
    </>
  )
}

/* ---- the pill ---- */

type PillState = 'out' | 'idle' | 'playing' | 'paused'

const pillState = (room: Room | null | undefined): PillState => !room ? 'out' : room.item_id === null ? 'idle' : room.phase === 'playing' ? 'playing' : 'paused'

/** The people in the room, without this user. */
const others = (members: Member[], meId: Member['id'] | null): Member[] => {
  const me = findMe(members, meId)
  return onePerUser(members, meId).filter((m) => !me || !sameId(m.user_id, me.user_id))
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
  const watchTogether = useWatchTogether()
  const join = useJoinNotice()
  const title = useRoomTitle()
  const room = watchTogether?.room
  const state = pillState(room)
  const needsYou = !!room && !!join.notice
  const inner = useRef<HTMLSpanElement>(null)
  const box = useRef<HTMLSpanElement>(null)
  const marq = useRef<HTMLSpanElement>(null)
  const width = useWidth(inner)

  const text = !room ? '' : needsYou ? (join.notice!.by ? `${join.notice!.by} started ${noticeTitle(join.notice!.title)}` : noticeTitle(join.notice!.title))
    : state === 'idle' ? room.name : title.parts ? shortTitle(title.parts) : ''
  const measured = useOverflow(box, marq, text)
  const over = room && text ? measured : 0
  const people = room ? others(watchTogether!.members, watchTogether!.memberId) : []
  const shown = people.slice(0, 2)
  const style = { width: width ?? undefined, '--wt-shift': `${-over}px`, '--wt-marquee-n': Math.max(8, Math.round(over / 4)) } as CSSProperties

  return (
    <span className="wt-pill" data-material="control" data-state={state} data-needs={needsYou || undefined} data-marquee={over > 0 || undefined} style={style}>
      <span ref={inner} className="wt-pill-in">
        <button ref={trigger} type="button" className="icon-btn hm-round wt-btn" aria-label={label} aria-expanded={open} aria-haspopup="dialog"
          title={room && text ? text : undefined} data-pulse={prompt || undefined} onClick={onToggle}>
          {!room ? <span key="out" className="wt-fade"><WatchTogetherIcon /></span> : (
            <>
              <Still key={`still-${String(room.item_id)}`} srcs={state === 'idle' ? undefined : title.info?.posters} className="wt-still wt-fade" />
              <span key={`state-${state}`} className="wt-status wt-fade" aria-hidden="true">
                {state === 'playing' ? <span className="wt-bars"><i /><i /><i /></span> : state === 'paused' ? <PauseIcon /> : null}
              </span>
              <span ref={box} className="wt-txt">
                <span ref={marq} key={text} className="wt-marq wt-fade">{text}</span>
              </span>
              {shown.length > 0 && (
                <span className="wt-avs" aria-hidden="true">
                  {shown.map((m) => <span key={String(m.user_id)} className="wt-av" data-ring={needsAttention(markOf(m, room)) || undefined}><Avatar name={m.name} /></span>)}
                  {people.length > 2 && <span className="wt-more">+{people.length - 2}</span>}
                </span>
              )}
            </>
          )}
        </button>
        {needsYou && <button type="button" className="btn primary wt-pill-join wt-fade" onClick={join.join}>Join</button>}
      </span>
    </span>
  )
}

/** "SPY x FAMILY · S1 E4" for an episode, the title for a movie. */
const noticeTitle = (title: string): string => shortTitle(titleParts(title))
