// The views inside the Lounge widget: rooms to join, the room, its settings and the invite picker.
import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from 'react'
import { AddIcon, ApiError, Avatar, BackIcon, CheckIcon, CloneIcon, ConfirmDialog, CrownIcon, InviteIcon, JoinIcon, LinkIcon, LockIcon, LoungeIcon, Menu, MovieIcon, OpenPlayerIcon, PowerIcon, SettingGroup, SettingRow, SettingStepperRow, SettingSwitchRow, SettingValueRow, SearchIcon, SignOutIcon, SlidersIcon, TextInput, isCommitEnter } from '@kow/shared'
import { useRawPlay } from '../player/context'
import { useCurrentLounge, useInvitable, useLoungeList, useRoomItem, previewLounge, type LoungeInvitable, type LoungeListEntry } from './api'
import { isActing, isHost, isHostLike, findMe, hostOf, joinErrorText, markOf, MARK_LABEL, noTitle, positionNow, sameId, shortTitle, stateLine, successor, titleParts, type MarkKind } from './roster'
import { Still, useRoomTitle } from './roomTitle'
import { stamp } from '../player/time'
import { CreateRoomField, StartLoungeDialog } from './StartLounge'
import { FieldRow } from './FieldRow'
import type { Member, Settings } from './protocol'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'
import { setLoungePrefs, useLoungePrefs } from './prefs'
import { RoomClock } from './RoomClock'

type View = 'main' | 'settings' | 'invite'

export function LoungePanel({ onClose, variant }: { onClose: () => void; variant: 'header' | 'player' }) {
  const lounge = useLounge()
  const session = useLoungeSession()
  const [view, setView] = useState<View>('main')
  if (lounge?.room) {
    if (view === 'settings') return <SettingsView onBack={() => setView('main')} />
    if (view === 'invite') return <InviteView onBack={() => setView('main')} />
    return <RoomView onView={setView} onClose={onClose} variant={variant} />
  }
  if (session.entered) return <Joining />
  return <Browse />
}

/** What a view puts in the phone drawer's header: its title, a Back arrow for a sub-view, and Settings for the host. */
export interface SheetHead { title: string; back?: () => void; settings?: () => void }
/** Set by the phone drawer (LoungeWidget): a view then hands its header to the drawer instead of drawing its own. */
export const SheetHeadContext = createContext<((head: SheetHead) => void) | null>(null)

/** Hands the header to the phone drawer, when there is one. True when it did, so the view draws no header of its own. */
function useSheetHead(head: SheetHead): boolean {
  const set = useContext(SheetHeadContext)
  // The callbacks change on every render; the drawer gets stable ones that call the latest, so this runs only when the
  // title or the set of buttons changes.
  const latest = useRef(head)
  useLayoutEffect(() => { latest.current = head })
  const { title } = head
  const hasBack = !!head.back
  const hasSettings = !!head.settings
  useLayoutEffect(() => {
    set?.({
      title,
      back: hasBack ? () => latest.current.back?.() : undefined,
      settings: hasSettings ? () => latest.current.settings?.() : undefined,
    })
  }, [set, title, hasBack, hasSettings])
  return !!set
}

function Head({ title, onBack, children }: { title: string; onBack?: () => void; children?: ReactNode }) {
  const inSheet = useSheetHead({ title, back: onBack })
  if (inSheet) return null
  return (
    <header className="lg-head">
      {onBack && <button type="button" className="icon-btn lg-back" aria-label="Back" onClick={onBack}><BackIcon /></button>}
      <h2>{title}</h2>
      {children}
    </header>
  )
}

/* ---- not in a room ---- */

function Joining() {
  const lounge = useLounge()
  const session = useLoungeSession()
  const failed = lounge?.error
  return (
    <section className="lg-view" aria-label="Joining">
      <Head title="Lounge Room" />
      <p className="lg-note" role="status">{failed ? joinErrorText(failed) : lounge?.pending ? 'Asking the host…' : 'Joining…'}</p>
      <div className="lg-actions"><button type="button" className="btn" onClick={session.exit}>{failed ? 'Back' : 'Cancel'}</button></div>
    </section>
  )
}

/** How the room lets this person in, when it is not simply open. */
function access(e: LoungeListEntry): { text: string; lock?: boolean } | undefined {
  if (e.full) return { text: 'Full' }
  if (e.join === 'locked') return { text: 'Code needed', lock: true }
  if (e.join === 'invited') return { text: 'Invited' }
  return undefined
}

/** One room to join: a picture of its title, the name, the title, the host and the size, and a Join button. A locked
    room asks for its code under the card. */
function RoomCard({ e, asking, onJoin, children }: { e: LoungeListEntry; asking: boolean; onJoin: () => void; children?: ReactNode }) {
  const art = useRoomItem(e.item?.id ?? null, e.item?.kind, null).data
  const title = e.item ? shortTitle(titleParts(e.item.title)) : undefined
  const how = access(e)
  return (
    <li className="lg-room" data-material="well" data-full={e.full || undefined}>
      <div className="lg-room-row">
        <Still srcs={art?.stills} className="lg-room-art" />
        <span className="lg-main">
          <b>{e.name}</b>
          <span className="lg-room-title" data-none={title ? undefined : ''}>{title ?? 'No title yet'}</span>
        </span>
        <button type="button" className="btn lg-room-join" data-material="control" disabled={e.full} onClick={onJoin}
          aria-label={`Join ${e.name}${how ? ` (${how.text})` : ''}`} title={e.full ? 'This room is full' : undefined}
          aria-expanded={e.join === 'locked' ? asking : undefined}><JoinIcon />Join</button>
      </div>
      <div className="lg-room-meta">
        <Faces e={e} />
        <span className="lg-room-who">{e.host.name} · {e.member_count} {e.member_count === 1 ? 'member' : 'members'}</span>
        {how && <span className="lg-room-tag">{how.lock && <LockIcon />}{how.text}</span>}
      </div>
      {children}
    </li>
  )
}

/** The host's face with a crown, in front, and up to 3 other members behind it. */
function Faces({ e }: { e: LoungeListEntry }) {
  const others = e.members.filter((m) => !sameId(m.id, e.host.id)).slice(0, 3)
  return (
    <span className="lg-faces" aria-hidden="true">
      <span className="lg-face" data-host=""><CrownIcon className="lg-face-crown" /><Avatar name={e.host.name} /></span>
      {others.map((m) => <span key={m.id} className="lg-face"><Avatar name={m.name} /></span>)}
    </span>
  )
}

/** The open rooms to join. A locked room asks for its code in place. The room this person is in is not listed again. */
export function RoomList() {
  const session = useLoungeSession()
  const list = useLoungeList()
  const [asking, setAsking] = useState<string | null>(null)
  const [code, setCode] = useState('')
  const join = (e: LoungeListEntry) => {
    if (e.join === 'locked') { setAsking(asking === e.id ? null : e.id); setCode(''); return }
    session.enter({ id: e.id })
  }
  const rooms = list.data?.filter((e) => !session.entered || !sameId(e.id, session.entered.id))
  const ownListed = !!session.entered && !!list.data && rooms!.length < list.data.length
  return (
    <>
      {!!rooms?.length && (
        <ul className="lg-list" aria-label="Rooms">
          {rooms.map((e) => (
            <RoomCard key={e.id} e={e} asking={asking === e.id} onJoin={() => join(e)}>
              {asking === e.id && (
                <form className="lg-inline lg-room-code" onSubmit={(ev) => { ev.preventDefault(); if (code.trim()) session.enter({ id: e.id, code: code.trim() }) }}>
                  <TextInput aria-label={`Code for ${e.name}`} placeholder="Room code" value={code} autoComplete="off" data-autofocus onChange={(ev) => setCode(ev.target.value)} />
                  <button type="submit" className="btn primary" disabled={!code.trim()}>Join</button>
                </form>
              )}
            </RoomCard>
          ))}
        </ul>
      )}
      {list.isSuccess && rooms!.length === 0 && !ownListed && (
        <div className="lg-empty" data-material="well">
          <span className="lg-empty-icon"><LoungeIcon /></span>
          <b>No rooms to join right now.</b>
          <span className="lg-note-small">Start one, or join with a code.</span>
        </div>
      )}
      {list.isError && <p className="lg-note" role="alert">Could not load the rooms.</p>}
    </>
  )
}

/** The "Join with a code" field and its Join button. With `onCancel` it is the popover's version (see `FieldRow`). */
export function JoinWithCode({ onCancel }: { onCancel?: () => void } = {}) {
  const session = useLoungeSession()
  const [typed, setTyped] = useState('')
  const [problem, setProblem] = useState<string>()
  const [busy, setBusy] = useState(false)
  const byCode = async () => {
    const value = typed.trim()
    setBusy(true)
    setProblem(undefined)
    try {
      const preview = await previewLounge(value)
      session.enter({ id: preview.id, code: value })
    } catch (err) {
      setProblem(joinErrorText(err instanceof ApiError ? err.code : 'unknown'))
    } finally {
      setBusy(false)
    }
  }
  return (
    <FieldRow from="join" label="Join with a code" placeholder="Join with a code" value={typed} onChange={(v) => { setTyped(v); setProblem(undefined) }}
      canSubmit={!busy && !!typed.trim()} submitLabel="Join" icon={<JoinIcon />} onSubmit={() => void byCode()} onCancel={onCancel} problem={problem} />
  )
}

/** "Start a Lounge Room", which opens the dialog that names and creates one. */
export function StartRoom() {
  const [starting, setStarting] = useState(false)
  return (
    <>
      <button type="button" className="btn primary lg-start" aria-haspopup="dialog" onClick={() => setStarting(true)}><AddIcon />Start a Lounge Room</button>
      {starting && <StartLoungeDialog onClose={() => setStarting(false)} />}
    </>
  )
}

/** The note a room leaves behind ("The host ended the room."), with OK. */
export function Farewell() {
  const session = useLoungeSession()
  if (!session.farewell) return null
  return <p className="lg-note" role="status">{session.farewell} <button type="button" className="lg-link" onClick={session.clearFarewell}>OK</button></p>
}

/** The popover's two actions side by side. Each opens its field in their place: Join with code asks for a code, Create
    room for an optional name. Cancel brings the two buttons back, with focus on the one that was used. */
export function BrowseActions() {
  const [open, setOpen] = useState<'join' | 'create' | null>(null)
  const [back, setBack] = useState<'join' | 'create' | null>(null)
  const pair = useRef<HTMLDivElement>(null)
  useEffect(() => { if (!open && back) pair.current?.querySelector<HTMLButtonElement>(`[data-act="${back}"]`)?.focus() }, [open, back])
  const cancel = () => { setBack(open); setOpen(null) }
  return (
    <div className="lg-browse-foot">
      {open === 'join' && <JoinWithCode onCancel={cancel} />}
      {open === 'create' && <CreateRoomField onCancel={cancel} />}
      {!open && (
        <div className="lg-pair" ref={pair} data-back={back ?? undefined}>
          <button type="button" className="btn lg-start" data-material="control" data-act="join" onClick={() => setOpen('join')}><JoinIcon />Join with code</button>
          <button type="button" className="btn primary lg-start" data-act="create" onClick={() => setOpen('create')}><AddIcon />Create room</button>
        </div>
      )}
    </div>
  )
}

function Browse() {
  return (
    <section className="lg-view" aria-label="Lounge Rooms">
      <Head title="Lounge Rooms" />
      <Farewell />
      <RoomList />
      <BrowseActions />
    </section>
  )
}

/* ---- in a room ---- */

function MarkText({ kind }: { kind: MarkKind }) {
  return <span className="lg-mark" data-mark={kind}>{MARK_LABEL[kind]}</span>
}

/** The colour of a member's status dot: in sync, quiet (idle or offline), or asking for attention. */
const dotOf = (kind: MarkKind): 'sync' | 'quiet' | 'warn' => (kind === 'sync' ? 'sync' : kind === 'idle' || kind === 'offline' ? 'quiet' : 'warn')

/** One member: avatar with the status dot, name, crown or Acting host, and the mark. With `actions` (the host or acting
    host looking at someone they may act on) the whole row is a button that opens a menu of them. */
export function MemberRow({ m, children, plain, actions }: { m: Member; children?: ReactNode; plain?: boolean; actions?: MemberAction[] }) {
  const lounge = useLounge()!
  const room = lounge.room!
  const host = isHost(room, m)
  const acting = isActing(room, m)
  const kind = markOf(m, room)
  const body = (
    <>
      <span className="lg-avatar"><Avatar name={m.name} />{!plain && <i className="lg-dot" data-dot={dotOf(kind)} aria-hidden="true" />}</span>
      <span className="lg-name">{m.name}</span>
      {host && <span className="lg-crown" role="img" aria-label="Host"><CrownIcon /></span>}
      {acting && <span className="lg-mark">Acting host</span>}
      {plain ? kind !== 'sync' && <MarkText kind={kind} /> : <span className="lg-state-text" data-mark={kind}>{MARK_LABEL[kind]}</span>}
    </>
  )
  return (
    <li className="lg-member" data-offline={!m.connected || undefined} data-acts={actions?.length ? '' : undefined}>
      {actions?.length
        ? <Menu label={`Actions for ${m.name}`} triggerLabel={`${m.name}, ${MARK_LABEL[kind]}. Actions`} triggerTitle={m.name} triggerClassName="lg-member-btn" phoneAlign="end"
            items={actions.map((x) => ({ label: x.label, tone: x.tone, onSelect: x.onSelect }))}>{body}</Menu>
        : body}
      {children}
    </li>
  )
}

/** The members, each row with its menu for the host or acting host. Remove from room asks first. */
export function MemberList({ className, panel }: { className?: string; panel?: boolean }) {
  const lounge = useLounge()!
  const actionsFor = useMemberActions()
  const [removing, setRemoving] = useState<Member | null>(null)
  return (
    <>
      <ul className={['lg-members', className].filter(Boolean).join(' ')} aria-label="Members" data-material={panel ? 'panel' : undefined}>
        {lounge.members.map((m) => (
          <MemberRow key={String(m.id)} m={m} actions={actionsFor(m).map((x) => (x.id === 'kick' ? { ...x, onSelect: () => setRemoving(m) } : x))} />
        ))}
      </ul>
      {removing && (
        <ConfirmDialog layer="page" title={`Remove ${removing.name}?`} confirmLabel="Remove from room" tone="danger"
          onCancel={() => setRemoving(null)} onConfirm={() => { lounge.send({ t: 'kick', member: removing.id }); setRemoving(null) }}>
          {removing.name} leaves the room now.
        </ConfirmDialog>
      )}
    </>
  )
}

/** Moves the clock on once a second while the room plays, so the time keeps counting. */
function useServerNow(): number {
  const lounge = useLounge()
  const [now, setNow] = useState(() => lounge?.serverNow() ?? 0)
  const playing = lounge?.room?.phase === 'playing'
  useEffect(() => {
    if (!lounge) return
    const tick = () => setNow(lounge.serverNow())
    tick()
    if (!playing) return
    const t = window.setInterval(tick, 1000)
    return () => window.clearInterval(t)
  }, [lounge, playing])
  return now
}

const PHASE_WORD = { playing: 'Playing', paused: 'Paused', waiting: 'Waiting', ended: 'Ended', idle: 'No title' } as const

/** An icon button of the panel: its name is the tooltip and the accessible name. */
function IconAct({ label, onClick, tone, disabled, children, ref }: { label: string; onClick: () => void; tone?: 'danger'; disabled?: boolean; children: ReactNode; ref?: Ref<HTMLButtonElement> }) {
  return <button ref={ref} type="button" className="icon-btn lg-act" data-tone={tone} aria-label={label} title={label} disabled={disabled} onClick={onClick}>{children}</button>
}

export function NowPlaying({ onOpen }: { onOpen?: () => void }) {
  const lounge = useLounge()!
  const room = lounge.room!
  const title = useRoomTitle()
  const now = useServerNow()
  const parts = title.parts
  const at = positionNow(room, now)
  const length = title.info?.durationMs ? title.info.durationMs / 1000 : 0
  const shown = length ? Math.min(at, length) : at
  const word = !lounge.connected ? 'Reconnecting…' : room.phase === 'waiting' ? stateLine(room, lounge.members, now) : PHASE_WORD[room.phase]
  const line = parts?.season !== undefined ? [`S${parts.season}`, `E${parts.episode}`, parts.episodeTitle].filter(Boolean).join(' · ') : null
  return (
    // The whole card opens the player; the icon button is the way in for the keyboard.
    <div className="lg-now" data-material="well" data-open={onOpen ? '' : undefined} onClick={onOpen} role="presentation">
      <Still srcs={title.info?.stills} className="lg-now-still" />
      <div className="lg-now-main">
        <span className="lg-now-label" role="status">Now playing · {word}</span>
        <b className="lg-now-show">{parts?.show ?? title.ref?.title ?? ''}</b>
        {line && <span className="lg-now-ep">{line}</span>}
      </div>
      {onOpen && <IconAct label="Open player" onClick={() => onOpen()}><OpenPlayerIcon /></IconAct>}
      <div className="lg-now-bar">
        <span className="lg-progress" aria-hidden="true"><i style={{ width: `${length ? (shown / length) * 100 : 0}%` }} /></span>
        <span className="lg-now-times"><span>{stamp(shown)}</span>{length > 0 && <span>{stamp(Math.max(0, length - shown))} left</span>}</span>
      </div>
    </div>
  )
}

export function NoTitle({ hostLike }: { hostLike: boolean }) {
  const lounge = useLounge()!
  const host = hostOf(lounge.room!, lounge.members)
  return (
    <div className="lg-empty" data-material="pending">
      <span className="lg-empty-icon" aria-hidden="true"><MovieIcon /></span>
      <b>No title yet</b>
      {lounge.stoppedBy && <span className="lg-note-small" role="status">{lounge.stoppedBy} stopped the video</span>}
      <span className="lg-hint">{hostLike ? 'Play any title to watch it here.' : `${host?.name ?? 'The host'} picks what to watch.`}</span>
    </div>
  )
}

type ExitAsk = 'leave' | 'end'

/** Leave and End for this person. The host must confirm before ending, and before leaving when someone else becomes host
    (`heir`). `done` runs after either (the panel closes). */
function useExit(done: () => void) {
  const lounge = useLounge()!
  const session = useLoungeSession()
  const room = lounge.room!
  const me = findMe(lounge.members, lounge.memberId)
  const imHost = !!me && isHost(room, me)
  const heir = imHost ? successor(room, lounge.members, me) : undefined
  const leave = () => { lounge.send({ t: 'leave' }); session.exit(); done() }
  const end = () => { lounge.send({ t: 'end' }); done() }
  return { imHost, heir, leave, end }
}

/** Leave and End (host only). `form` is the panel's icon buttons or the page's full-width buttons. The page asks in a
    dialog (Leave only when someone else becomes host). The panel calls `onAsk`, and its bottom row changes to the
    question (ExitConfirm). `focus` puts focus back on the
    button that asked, after Cancel. */
export function RoomExit({ done, form, onAsk, focus }: { done: () => void; form: 'icons' | 'buttons'; onAsk?: (ask: ExitAsk) => void; focus?: ExitAsk }) {
  const { imHost, heir, leave, end } = useExit(done)
  const [confirm, setConfirm] = useState(false)
  const [confirmEnd, setConfirmEnd] = useState(false)
  const leaveRef = useRef<HTMLButtonElement>(null)
  const endRef = useRef<HTMLButtonElement>(null)
  useEffect(() => { (focus === 'end' ? endRef : focus === 'leave' ? leaveRef : null)?.current?.focus() }, [focus])
  // The panel asks everyone before leaving. The page asks only the host who hands over the room.
  const askLeave = () => (onAsk ? onAsk('leave') : heir ? setConfirm(true) : leave())
  const askEnd = () => (onAsk ? onAsk('end') : setConfirmEnd(true))
  return (
    <>
      {form === 'icons' ? (
        <>
          <IconAct ref={leaveRef} label="Leave room" onClick={askLeave}><SignOutIcon /></IconAct>
          {imHost && <IconAct ref={endRef} label="End room" tone="danger" onClick={askEnd}><PowerIcon /></IconAct>}
        </>
      ) : (
        <div className="lgp-exit">
          <button ref={leaveRef} type="button" className="btn lgp-wide" onClick={askLeave}><SignOutIcon />Leave room</button>
          {imHost && <button ref={endRef} type="button" className="btn lgp-wide lgp-danger" onClick={askEnd}><PowerIcon />End room</button>}
        </div>
      )}
      {confirmEnd && (
        <ConfirmDialog layer="page" title="End the room?" confirmLabel="End room" tone="danger" returnFocus={endRef}
          onCancel={() => setConfirmEnd(false)} onConfirm={() => { setConfirmEnd(false); end() }}>
          The room ends for everyone.
        </ConfirmDialog>
      )}
      {confirm && (
        <ConfirmDialog layer="page" title="Leave the room?" confirmLabel="Leave room" tone="danger" returnFocus={leaveRef}
          onCancel={() => setConfirm(false)} onConfirm={() => { setConfirm(false); leave() }}>
          You are the host. {heir?.name} becomes the host when you leave.
        </ConfirmDialog>
      )}
    </>
  )
}

/** The panel's bottom row while it asks to end or leave: the question, Cancel and the red confirm button, in place of the
    row's buttons (the same swap as "Join with code"). Focus starts on Cancel. Esc or Cancel goes back. */
function ExitConfirm({ ask, heir, onCancel, onConfirm }: { ask: ExitAsk; heir?: string; onCancel: () => void; onConfirm: () => void }) {
  const row = useRef<HTMLDivElement>(null)
  const cancel = useRef<HTMLButtonElement>(null)
  const latest = useRef(onCancel)
  useLayoutEffect(() => { latest.current = onCancel })
  useEffect(() => {
    cancel.current?.focus()
    const el = row.current
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); latest.current() } }
    el?.addEventListener('keydown', esc)
    return () => el?.removeEventListener('keydown', esc)
  }, [])
  const end = ask === 'end'
  return (
    <div ref={row} className="lg-bar lg-ask" role="group" aria-label={end ? 'End the room' : 'Leave the room'} data-own-escape="">
      <span className="lg-ask-text">{end ? 'End for everyone?' : heir ? `Leave? ${heir} becomes host.` : 'Leave the room?'}</span>
      <button ref={cancel} type="button" className="btn lg-ask-btn" data-material="control" onClick={onCancel}>Cancel</button>
      <button type="button" className="btn danger lg-ask-btn" onClick={onConfirm}>{end ? <><PowerIcon />End room</> : <><SignOutIcon />Leave</>}</button>
    </div>
  )
}

export interface MemberAction { id: 'transfer' | 'acting' | 'kick'; label: string; tone?: 'danger'; onSelect: () => void }

/** What the person may do to another member. Empty for themselves and for someone who is not the host or acting host.
    - Make host: the host, for a connected member.
    - Make acting host: the acting host, for a connected member with their own access who is not the host.
    - Remove from room: the host for anyone, the acting host for anyone but the host. */
export function useMemberActions(): (m: Member) => MemberAction[] {
  const lounge = useLounge()!
  const room = lounge.room!
  const me = findMe(lounge.members, lounge.memberId)
  const like = isHostLike(room, me)
  const imHost = !!me && isHost(room, me)
  return (m) => {
    if (!like || (me && sameId(m.id, me.id))) return []
    const targetHost = isHost(room, m)
    return [
      ...(imHost && m.connected ? [{ id: 'transfer' as const, label: 'Make host', onSelect: () => lounge.send({ t: 'transfer', member: m.id }) }] : []),
      ...(!imHost && !targetHost && m.connected && m.own_access ? [{ id: 'acting' as const, label: 'Make acting host', onSelect: () => lounge.send({ t: 'transfer_acting', member: m.id }) }] : []),
      ...(imHost || !targetHost ? [{ id: 'kick' as const, label: 'Remove from room', tone: 'danger' as const, onSelect: () => lounge.send({ t: 'kick', member: m.id }) }] : []),
    ]
  }
}

/** Now Playing, or the empty frame with no title. `onOpen` opens the player from the card. */
export function RoomNow({ onOpen }: { onOpen?: () => void }) {
  const lounge = useLounge()!
  const room = lounge.room!
  const like = isHostLike(room, findMe(lounge.members, lounge.memberId))
  return noTitle(room) ? <NoTitle hostLike={like} /> : <NowPlaying onOpen={onOpen} />
}

function RoomView({ onView, onClose, variant }: { onView: (v: View) => void; onClose: () => void; variant: 'header' | 'player' }) {
  const lounge = useLounge()!
  const play = useRawPlay()
  const current = useCurrentLounge()
  const room = lounge.room!
  const openPlayer = () => {
    play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
    onClose()
  }
  const openSettings = useCallback(() => onView('settings'), [onView])
  // In the phone drawer the room's name and Settings go in the drawer's header.
  // Every member opens Settings: the device's own settings are there (the room's are read-only for a guest).
  const inSheet = useSheetHead({ title: room.name, settings: openSettings })
  // End and Leave ask in the bottom row. `back` marks the row that comes back after Cancel.
  const exit = useExit(onClose)
  const [ask, setAsk] = useState<ExitAsk | null>(null)
  const [back, setBack] = useState<ExitAsk>()

  return (
    <section className="lg-view" aria-label={room.name}>
      <RoomNow onOpen={variant === 'header' ? openPlayer : undefined} />
      <RoomClock place="menu" />
      <MemberList />
      {ask ? (
        <ExitConfirm ask={ask} heir={exit.heir?.name} onCancel={() => { setBack(ask); setAsk(null) }} onConfirm={ask === 'end' ? exit.end : exit.leave} />
      ) : (
        <div className="lg-bar" data-back={back}>
          <span className="lg-bar-side">
            <IconAct label="Invite" onClick={() => onView('invite')}><InviteIcon /></IconAct>
          </span>
          {!inSheet && <button type="button" className="btn lg-bar-settings" onClick={openSettings}><SlidersIcon />Settings</button>}
          <span className="lg-bar-side lg-bar-end">
            <RoomExit done={onClose} form="icons" onAsk={setAsk} focus={back} />
          </span>
        </div>
      )}
    </section>
  )
}

/* ---- settings ---- */

const CONTROL = [{ value: 'everyone', label: 'Everyone' }, { value: 'host', label: 'Host only' }] as const
const CONTROL_NOTE = { everyone: 'Everyone can play, pause and seek.', host: 'Only the host and the acting host can play, pause and seek.' }
const STALL = [{ value: 'pause_once', label: 'Pause once' }, { value: 'never', label: 'Never pause' }, { value: 'always', label: 'Always pause' }] as const
const STALL_NOTE = {
  pause_once: 'The room waits for a member who stalls. After 3 stalls, that member catches up alone.',
  never: 'The room plays on. A member who stalls catches up alone.',
  always: 'The room waits each time a member stalls.',
}
const ACCESS = [{ value: 'open', label: 'Open' }, { value: 'closed', label: 'Closed' }, { value: 'hidden', label: 'Hidden' }] as const
const ACCESS_NOTE = { open: 'Anyone with access can join.', closed: 'People need the code or an invite.', hidden: 'Only invited people see the room.' }
/** The wait choices (seconds), inside the range moss takes (3 to 30 s). */
const WAITS = [3, 5, 10, 20, 30]
export const MEMBER_LIMIT = { min: 2, max: 16 }

/** A number that the person steps: shown at once, sent to the room when the steps stop. */
function useStepped(value: number, commit: (v: number) => void): [number, (v: number) => void] {
  const [own, setOwn] = useState<number>()
  const timer = useRef(0)
  useEffect(() => () => window.clearTimeout(timer.current), [])
  return [own ?? value, (v) => {
    setOwn(v)
    window.clearTimeout(timer.current)
    timer.current = window.setTimeout(() => { commit(v); setOwn(undefined) }, 300)
  }]
}

/** The room's settings as a grouped list: the name, then Playback, Joining and Waiting. A change is sent at once (the
    name when it is left or Enter is pressed; the member limit when the steps stop). Only the host and the acting host
    can change them. */
export function SettingsFields() {
  const lounge = useLounge()!
  const room = lounge.room!
  const s = room.settings
  const me = findMe(lounge.members, lounge.memberId)
  const like = isHostLike(room, me)
  const [name, setName] = useState(s.name)
  const [seen, setSeen] = useState(s.name)
  if (s.name !== seen) { setSeen(s.name); setName(s.name) }
  const set = (settings: Partial<Settings>) => lounge.send({ t: 'set_settings', ...settings })
  const saveName = () => { const t = name.trim(); if (t && t !== s.name) set({ name: t }) }
  const [limit, stepLimit] = useStepped(s.max_members, (v) => set({ max_members: v }))
  const wait = Math.round(s.gate_timeout_ms / 1000)
  const waits = (WAITS.includes(wait) ? WAITS : [...WAITS, wait].sort((x, y) => x - y)).map((n) => ({ value: String(n), label: `${n} s` }))

  return (
    <div className="lg-settings">
      <DeviceSettings />
      {!like && <p className="lg-hint">Only the host can change the room settings.</p>}
      <SettingGroup title="Room">
        <SettingRow label="Name">
          <TextInput className="lg-name-input" aria-label="Name" value={name} maxLength={40} readOnly={!like} onChange={(e) => setName(e.target.value)} onBlur={saveName} onKeyDown={(e) => { if (isCommitEnter(e)) saveName() }} />
        </SettingRow>
      </SettingGroup>
      <SettingGroup title="Playback" footer={`${CONTROL_NOTE[s.control]} ${STALL_NOTE[s.stall_policy]}`}>
        <SettingValueRow label="Who controls playback" value={s.control} choices={CONTROL} disabled={!like} onChange={(v) => set({ control: v })} />
        <SettingValueRow label="When someone stalls" value={s.stall_policy} choices={STALL} disabled={!like} onChange={(v) => set({ stall_policy: v })} />
        <SettingSwitchRow label="Play the next episode" checked={s.auto_next} disabled={!like} onChange={(v) => set({ auto_next: v })} />
      </SettingGroup>
      <SettingGroup title="Joining" footer={ACCESS_NOTE[s.access]}>
        <SettingValueRow label="Who can join" value={s.access} choices={ACCESS} disabled={!like} onChange={(v) => set({ access: v })} />
        <SettingStepperRow label="Member limit" value={limit} min={MEMBER_LIMIT.min} max={MEMBER_LIMIT.max} disabled={!like} onChange={stepLimit} />
      </SettingGroup>
      <SettingGroup title="Waiting" footer="The room waits this long for a slow member, then plays on.">
        <SettingValueRow label="Wait for slow members" value={String(wait)} choices={waits} disabled={!like} onChange={(v) => set({ gate_timeout_ms: Number(v) * 1000 })} />
      </SettingGroup>
    </div>
  )
}

const PLACES = [{ value: 'player', label: 'Player' }, { value: 'menu', label: 'Lounge menu' }] as const

/** This device's own Lounge settings: any member changes them, and they stay on this device. */
function DeviceSettings() {
  const p = useLoungePrefs()
  return (
    <>
      <SettingGroup title="This device" footer="Small gaps to the room close without a seek: the video plays up to 5% faster or slower. Off: a seek closes them.">
        <SettingSwitchRow label="Speed up or slow down to catch up" checked={p.nudge} onChange={(v) => setLoungePrefs({ nudge: v })} />
      </SettingGroup>
      <SettingGroup title="Debug" footer="The gap is this device against the room: + is ahead, − is behind.">
        <SettingSwitchRow label="Show Lounge Room time" checked={p.showRoomTime} onChange={(v) => setLoungePrefs({ showRoomTime: v })} />
        <SettingSwitchRow label="Show time gap" checked={p.showDelta} onChange={(v) => setLoungePrefs({ showDelta: v })} />
        <SettingValueRow label="Show them in" value={p.timePlace} choices={PLACES} disabled={!p.showRoomTime && !p.showDelta} onChange={(v) => setLoungePrefs({ timePlace: v })} />
      </SettingGroup>
    </>
  )
}

function SettingsView({ onBack }: { onBack: () => void }) {
  return (
    <section className="lg-view" aria-label="Room settings">
      <Head title="Room settings" onBack={onBack} />
      <SettingsFields />
    </section>
  )
}

/* ---- invite ---- */

function InviteView({ onBack }: { onBack: () => void }) {
  return (
    <section className="lg-view" aria-label="Invite">
      <Head title="Invite" onBack={onBack} />
      <InviteBody />
    </section>
  )
}

/** Find people to invite (the host or acting host; moss refuses anyone else), then the code with Copy invite link and
    Copy code. A guest sees the field turned off, and shares the link or the code. */
export function InviteBody() {
  const lounge = useLounge()!
  const session = useLoungeSession()
  const id = session.entered?.id
  const room = lounge.room!
  const like = isHostLike(room, findMe(lounge.members, lounge.memberId))
  const code = useCurrentLounge().data?.code
  const [find, setFind] = useState('')
  const [sent, setSent] = useState<string[]>([])
  const [ask, setAsk] = useState<LoungeInvitable | null>(null)
  const [copied, setCopied] = useState<'link' | 'code' | null>(null)
  // Only the host or acting host gets the people to invite.
  const people = useInvitable(like ? id : undefined)
  const shown = (people.data ?? []).filter((u) => u.name.toLowerCase().includes(find.trim().toLowerCase()))
  const link = code ? inviteLink(code) : ''
  const copy = (what: 'link' | 'code') => {
    const text = what === 'link' ? link : code
    if (!text) return
    void navigator.clipboard?.writeText(text).then(() => { setCopied(what); window.setTimeout(() => setCopied(null), 2000) })
  }
  const uninvite = (u: LoungeInvitable) => {
    lounge.send({ t: 'uninvite', user_id: u.id })
    setSent((list) => list.filter((id) => id !== u.id))
  }
  const invite = (u: LoungeInvitable, share: boolean) => {
    lounge.send({ t: 'invite', user_ids: [u.id] })
    if (share) lounge.send({ t: 'share', user_ids: [u.id] })
    setSent((list) => [...list, u.id])
    setAsk(null)
  }
  return (
    <>
      <div className="lg-find">
        <SearchIcon />
        <TextInput aria-label="Find people to invite" placeholder={like ? 'Find people to invite' : 'Only the host can invite people'} disabled={!like}
          value={find} autoComplete="off" onChange={(e) => setFind(e.target.value)} />
      </div>
      {like && (
        <>
          <ul className="lg-people" aria-label="People">
            {shown.map((u) => {
              const on = sent.includes(u.id)
              return (
                <li key={u.id} className="lg-person" data-sent={on || undefined}>
                  <span className="lg-avatar"><Avatar name={u.name} /></span>
                  <span className="lg-main">
                    <b>{u.name}</b>
                    {on ? <span>Invited</span> : !u.own_access && <span className="lg-person-warn">Can't open this title</span>}
                  </span>
                  <button type="button" className="icon-btn lg-join" data-material="control" data-on={on || undefined}
                    aria-label={on ? `Uninvite ${u.name}` : `Invite ${u.name}`} title={on ? 'Uninvite' : 'Invite'}
                    onClick={() => (on ? uninvite(u) : u.own_access ? invite(u, false) : setAsk(u))}>{on ? <CheckIcon /> : <AddIcon />}</button>
                </li>
              )
            })}
          </ul>
          {people.isSuccess && shown.length === 0 && <p className="lg-note">No one to invite.</p>}
          {people.isError && <p className="lg-note" role="alert">Could not load the people.</p>}
        </>
      )}
      <h3 className="lg-sub">Share</h3>
      <div className="lg-code" data-material="well">
        <span className="lg-code-text"><span>Room code</span><b>{code ?? '…'}</b></span>
        <IconAct label={copied === 'link' ? 'Copied' : 'Copy invite link'} disabled={!code} onClick={() => copy('link')}>{copied === 'link' ? <CheckIcon /> : <LinkIcon />}</IconAct>
        <IconAct label={copied === 'code' ? 'Copied' : 'Copy code'} disabled={!code} onClick={() => copy('code')}>{copied === 'code' ? <CheckIcon /> : <CloneIcon />}</IconAct>
      </div>
      {ask && (
        <ConfirmDialog layer="page" title="Share this title?" confirmLabel="Share" onCancel={() => setAsk(null)} onConfirm={() => invite(ask, true)}>
          {ask.name} can't access this title. Share it for this room?
        </ConfirmDialog>
      )}
    </>
  )
}

/** The absolute address of the join page for a code: this app's address with `#/lounge/<code>`. */
export function inviteLink(code: string, page: Pick<Location, 'origin' | 'pathname' | 'search'> = location): string {
  return `${page.origin}${page.pathname}${page.search}#/lounge/${encodeURIComponent(code)}`
}
