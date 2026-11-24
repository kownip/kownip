// The views inside the Lounge widget: rooms to join, the room, its settings and the invite picker.
import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from 'react'
import { ApiError, Avatar, BackIcon, CheckIcon, CloneIcon, ConfirmDialog, CrownIcon, InviteIcon, LinkIcon, Menu, MovieIcon, OpenPlayerIcon, PowerIcon, SettingGroup, SettingRow, SettingStepperRow, SettingSwitchRow, SettingValueRow, SignOutIcon, SlidersIcon, TextInput, isCommitEnter } from '@kow/shared'
import { useRawPlay } from '../player/context'
import { useCurrentLounge, useInvitable, useLoungeList, previewLounge, type LoungeInvitable, type LoungeListEntry } from './api'
import { isActing, isHost, isHostLike, findMe, hostOf, joinErrorText, markOf, MARK_LABEL, noTitle, positionNow, sameId, stateLine, successor, type MarkKind } from './roster'
import { Still, useRoomTitle } from './roomTitle'
import { stamp } from '../player/time'
import { StartLoungeDialog } from './StartLounge'
import type { Member, Settings } from './protocol'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'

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

function mark(e: LoungeListEntry): string {
  const part = e.join === 'open' ? 'Open' : e.join === 'invited' ? 'Closed · invited' : 'Closed · locked'
  return e.full ? `${part} · Full` : part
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
      <ul className="lg-list" aria-label="Rooms">
        {rooms?.map((e) => (
          <li key={e.id}>
            <button type="button" className="lg-room" data-material="well" disabled={e.full} onClick={() => join(e)} aria-label={`${e.name}, ${mark(e)}`} aria-expanded={e.join === 'locked' ? asking === e.id : undefined}>
              <span className="lg-main">
                <b>{e.name}</b>
                <span>{e.host.name} · {e.member_count} {e.member_count === 1 ? 'member' : 'members'}</span>
                <span className="lg-title">{e.item?.title ?? 'No title yet'}</span>
              </span>
              <span className="lg-mark">{mark(e)}</span>
            </button>
            {asking === e.id && (
              <form className="lg-inline" onSubmit={(ev) => { ev.preventDefault(); if (code.trim()) session.enter({ id: e.id, code: code.trim() }) }}>
                <TextInput aria-label={`Code for ${e.name}`} placeholder="Room code" value={code} autoComplete="off" data-autofocus onChange={(ev) => setCode(ev.target.value)} />
                <button type="submit" className="btn primary" disabled={!code.trim()}>Join</button>
              </form>
            )}
          </li>
        ))}
      </ul>
      {list.isSuccess && rooms!.length === 0 && !ownListed && <p className="lg-note">No rooms to join right now.</p>}
      {list.isError && <p className="lg-note" role="alert">Could not load the rooms.</p>}
    </>
  )
}

/** The "Join with a code" field and its Join button. */
export function JoinWithCode() {
  const session = useLoungeSession()
  const [typed, setTyped] = useState('')
  const [problem, setProblem] = useState<string>()
  const [busy, setBusy] = useState(false)
  const byCode = async () => {
    const value = typed.trim()
    if (!value) return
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
    <>
      <form className="lg-inline" onSubmit={(ev) => { ev.preventDefault(); void byCode() }}>
        <TextInput aria-label="Join with a code" placeholder="Join with a code" value={typed} autoComplete="off" onChange={(ev) => { setTyped(ev.target.value); setProblem(undefined) }} />
        <button type="submit" className="btn" disabled={busy || !typed.trim()}>Join</button>
      </form>
      {problem && <p className="lg-note" role="alert">{problem}</p>}
    </>
  )
}

/** "Start a Lounge Room", which opens the dialog that names and creates one. */
export function StartRoom() {
  const [starting, setStarting] = useState(false)
  return (
    <>
      <div className="lg-actions"><button type="button" className="btn primary" aria-haspopup="dialog" onClick={() => setStarting(true)}>Start a Lounge Room</button></div>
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

function Browse() {
  return (
    <section className="lg-view" aria-label="Lounge Rooms">
      <Head title="Lounge Rooms" />
      <Farewell />
      <RoomList />
      <JoinWithCode />
      <StartRoom />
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
function IconAct({ label, onClick, tone, children, ref }: { label: string; onClick: () => void; tone?: 'danger'; children: ReactNode; ref?: Ref<HTMLButtonElement> }) {
  return <button ref={ref} type="button" className="icon-btn lg-act" data-tone={tone} aria-label={label} title={label} onClick={onClick}>{children}</button>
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

/** Leave and End (host only), with their confirmations: the host is asked before leaving (someone else becomes host)
    and before ending. `done` runs after either (the drawer closes). `form` is the drawer's icon buttons or the page's
    full-width buttons. */
export function RoomExit({ done, form }: { done: () => void; form: 'icons' | 'buttons' }) {
  const lounge = useLounge()!
  const session = useLoungeSession()
  const room = lounge.room!
  const me = findMe(lounge.members, lounge.memberId)
  const imHost = !!me && isHost(room, me)
  const heir = imHost ? successor(room, lounge.members, me) : undefined
  const [confirm, setConfirm] = useState(false)
  const [confirmEnd, setConfirmEnd] = useState(false)
  const leaveRef = useRef<HTMLButtonElement>(null)
  const endRef = useRef<HTMLButtonElement>(null)
  const leave = () => { lounge.send({ t: 'leave' }); session.exit(); done() }
  const end = () => { lounge.send({ t: 'end' }); done() }
  const askLeave = () => (heir ? setConfirm(true) : leave())
  return (
    <>
      {form === 'icons' ? (
        <>
          <IconAct ref={leaveRef} label="Leave room" onClick={askLeave}><SignOutIcon /></IconAct>
          {imHost && <IconAct ref={endRef} label="End room" tone="danger" onClick={() => setConfirmEnd(true)}><PowerIcon /></IconAct>}
        </>
      ) : (
        <div className="lgp-exit">
          <button ref={leaveRef} type="button" className="btn lgp-wide" onClick={askLeave}><SignOutIcon />Leave room</button>
          {imHost && <button ref={endRef} type="button" className="btn lgp-wide lgp-danger" onClick={() => setConfirmEnd(true)}><PowerIcon />End room</button>}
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
  const like = isHostLike(room, findMe(lounge.members, lounge.memberId))
  const openPlayer = () => {
    play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
    onClose()
  }
  const openSettings = useCallback(() => onView('settings'), [onView])
  // In the phone drawer the room's name and Settings go in the drawer's header.
  const inSheet = useSheetHead({ title: room.name, settings: like ? openSettings : undefined })

  return (
    <section className="lg-view" aria-label={room.name}>
      <div className="lg-top">
        <RoomNow onOpen={variant === 'header' ? openPlayer : undefined} />
        {like && !inSheet && <span className="lg-top-gear"><IconAct label="Settings" onClick={openSettings}><SlidersIcon /></IconAct></span>}
      </div>
      <MemberList />
      <div className="lg-bar">
        <IconAct label="Invite" onClick={() => onView('invite')}><InviteIcon /></IconAct>
        <span className="lg-bar-gap" />
        <RoomExit done={onClose} form="icons" />
      </div>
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
      {!like && <p className="lg-hint">Only the host can change these.</p>}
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

/** Copy invite link, the code with its copy button, and (for the host or acting host) the people to invite. */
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
      <button type="button" className="btn primary lg-copy-link" disabled={!code} onClick={() => copy('link')}>
        <LinkIcon />{copied === 'link' ? 'Copied' : 'Copy invite link'}
      </button>
      {code && (
        <div className="lg-code" data-material="well">
          <span>Code</span><b>{code}</b>
          <IconAct label={copied === 'code' ? 'Copied' : 'Copy code'} onClick={() => copy('code')}>{copied === 'code' ? <CheckIcon /> : <CloneIcon />}</IconAct>
        </div>
      )}
      {like && (
        <>
          <h3 className="lg-sub">People</h3>
          <TextInput aria-label="Find a person" placeholder="Find a person" value={find} autoComplete="off" onChange={(e) => setFind(e.target.value)} />
          <ul className="lg-members" aria-label="People">
            {shown.map((u) => (
              <li key={u.id} className="lg-member">
                <span className="lg-avatar"><Avatar name={u.name} /></span>
                <span className="lg-name">{u.name}</span>
                {!u.own_access && <span className="lg-mark" data-mark="cant_play">No access</span>}
                {sent.includes(u.id)
                  ? <button type="button" className="btn" aria-label={`Uninvite ${u.name}`} onClick={() => uninvite(u)}>Uninvite</button>
                  : <button type="button" className="btn" aria-label={`Invite ${u.name}`} onClick={() => (u.own_access ? invite(u, false) : setAsk(u))}>Invite</button>}
              </li>
            ))}
          </ul>
          {people.isSuccess && shown.length === 0 && <p className="lg-note">No one to invite.</p>}
          {people.isError && <p className="lg-note" role="alert">Could not load the people.</p>}
        </>
      )}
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
