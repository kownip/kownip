// The views inside the Lounge widget: rooms to join, the room, its settings and the invite picker.
import { useEffect, useRef, useState, type ReactNode } from 'react'
import { ApiError, Avatar, BackIcon, ConfirmDialog, CrownIcon, GearIcon, Segmented, Slider, Switch, TextInput, isCommitEnter } from '@kow/shared'
import { usePlay } from '../player/context'
import { useCurrentLounge, useInvitable, useLoungeList, previewLounge, type LoungeInvitable, type LoungeListEntry } from './api'
import { isActing, isHost, isHostLike, findMe, joinErrorText, markOf, MARK_LABEL, noTitle, sameId, stateLine, successor, type MarkKind } from './roster'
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

const Head = ({ title, onBack, children }: { title: string; onBack?: () => void; children?: ReactNode }) => (
  <header className="lg-head">
    {onBack && <button type="button" className="icon-btn lg-back" aria-label="Back" onClick={onBack}><BackIcon /></button>}
    <h2>{title}</h2>
    {children}
  </header>
)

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

function Browse() {
  const session = useLoungeSession()
  const list = useLoungeList()
  const current = useCurrentLounge()
  const resume = current.data
  const [asking, setAsking] = useState<string | null>(null)
  const [code, setCode] = useState('')
  const [typed, setTyped] = useState('')
  const [problem, setProblem] = useState<string>()
  const [busy, setBusy] = useState(false)
  const [starting, setStarting] = useState(false)

  const join = (e: LoungeListEntry) => {
    if (e.join === 'locked') { setAsking(asking === e.id ? null : e.id); setCode(''); return }
    session.enter({ id: e.id })
  }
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
    <section className="lg-view" aria-label="Lounge Rooms">
      <Head title="Lounge Rooms" />
      {session.farewell && (
        <p className="lg-note" role="status">{session.farewell} <button type="button" className="lg-link" onClick={session.clearFarewell}>OK</button></p>
      )}
      {resume && (
        <div className="lg-row" data-material="well">
          <div className="lg-main"><b>{resume.name}</b><span>{resume.item?.title ?? 'No title yet'}</span></div>
          <button type="button" className="btn primary" onClick={() => session.enter({ id: resume.id })}>Resume</button>
        </div>
      )}
      <ul className="lg-list" aria-label="Rooms">
        {list.data?.map((e) => (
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
      {list.isSuccess && list.data.length === 0 && <p className="lg-note">No rooms to join right now.</p>}
      {list.isError && <p className="lg-note" role="alert">Could not load the rooms.</p>}
      <form className="lg-inline" onSubmit={(ev) => { ev.preventDefault(); void byCode() }}>
        <TextInput aria-label="Join with a code" placeholder="Join with a code" value={typed} autoComplete="off" onChange={(ev) => { setTyped(ev.target.value); setProblem(undefined) }} />
        <button type="submit" className="btn" disabled={busy || !typed.trim()}>Join</button>
      </form>
      {problem && <p className="lg-note" role="alert">{problem}</p>}
      <div className="lg-actions"><button type="button" className="btn primary" aria-haspopup="dialog" onClick={() => setStarting(true)}>Start a Lounge Room</button></div>
      {starting && <StartLoungeDialog onClose={() => setStarting(false)} />}
    </section>
  )
}

/* ---- in a room ---- */

function MarkText({ kind }: { kind: MarkKind }) {
  if (kind === 'sync') return null
  return <span className="lg-mark" data-mark={kind}>{MARK_LABEL[kind]}</span>
}

function MemberRow({ m, children }: { m: Member; children?: ReactNode }) {
  const lounge = useLounge()!
  const room = lounge.room!
  const host = isHost(room, m)
  const acting = isActing(room, m)
  return (
    <li className="lg-member" data-offline={!m.connected || undefined}>
      <span className="lg-avatar"><Avatar name={m.name} /></span>
      <span className="lg-name">{m.name}</span>
      {host && <span className="lg-crown" role="img" aria-label="Host"><CrownIcon /></span>}
      {acting && <span className="lg-mark">Acting host</span>}
      <MarkText kind={markOf(m, room)} />
      {children}
    </li>
  )
}

/** Moves the clock on once a second while the room plays, so "Playing · 12:04" keeps counting. */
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

function RoomView({ onView, onClose, variant }: { onView: (v: View) => void; onClose: () => void; variant: 'header' | 'player' }) {
  const lounge = useLounge()!
  const session = useLoungeSession()
  const play = usePlay()
  const current = useCurrentLounge()
  const room = lounge.room!
  const me = findMe(lounge.members, lounge.memberId)
  const like = isHostLike(room, me)
  const empty = noTitle(room)
  const now = useServerNow()
  const [copied, setCopied] = useState(false)
  const [confirm, setConfirm] = useState(false)
  const [confirmEnd, setConfirmEnd] = useState(false)
  const returnTo = useRef<HTMLButtonElement>(null)
  const endTo = useRef<HTMLButtonElement>(null)
  const code = current.data?.code
  const heir = me && isHost(room, me) ? successor(room, lounge.members, me) : undefined

  const copy = () => {
    if (!code) return
    void navigator.clipboard?.writeText(code).then(() => { setCopied(true); window.setTimeout(() => setCopied(false), 2000) })
  }
  const leave = () => {
    lounge.send({ t: 'leave' })
    session.exit()
    onClose()
  }
  const end = () => {
    lounge.send({ t: 'end' })
    onClose()
  }
  const openPlayer = () => {
    play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
    onClose()
  }

  return (
    <section className="lg-view" aria-label={room.name}>
      <Head title={room.name}>
        <button type="button" className="icon-btn lg-gear" aria-label="Settings" onClick={() => onView('settings')}><GearIcon /></button>
      </Head>
      {empty ? <p className="lg-title">No title yet</p> : current.data?.item && <p className="lg-title">{current.data.item.title}</p>}
      {empty && like && <p className="lg-hint">Open a title and choose Play in Lounge Room.</p>}
      <p className="lg-state" role="status">{lounge.connected ? stateLine(room, lounge.members, now) : 'Reconnecting…'}</p>
      <ul className="lg-members" aria-label="Members">
        {lounge.members.map((m) => <MemberRow key={String(m.id)} m={m} />)}
      </ul>
      {code && (
        <div className="lg-code" data-material="well">
          <span>Code</span><b>{code}</b>
          <button type="button" className="btn" onClick={copy}>{copied ? 'Copied' : 'Copy'}</button>
        </div>
      )}
      <div className="lg-actions">
        {like && <button type="button" className="btn" onClick={() => onView('invite')}>Invite</button>}
        {variant === 'header' && !empty && <button type="button" className="btn" onClick={openPlayer}>Open player</button>}
        <button ref={returnTo} type="button" className="btn danger" onClick={() => (heir ? setConfirm(true) : leave())}>Leave room</button>
        {me && isHost(room, me) && <button ref={endTo} type="button" className="btn danger" onClick={() => setConfirmEnd(true)}>End room</button>}
      </div>
      {confirmEnd && (
        <ConfirmDialog layer="page" title="End the room?" confirmLabel="End room" tone="danger" returnFocus={endTo}
          onCancel={() => setConfirmEnd(false)} onConfirm={() => { setConfirmEnd(false); end() }}>
          The room ends for everyone.
        </ConfirmDialog>
      )}
      {confirm && (
        <ConfirmDialog layer="page" title="Leave the room?" confirmLabel="Leave room" tone="danger" returnFocus={returnTo}
          onCancel={() => setConfirm(false)} onConfirm={() => { setConfirm(false); leave() }}>
          You are the host. {heir?.name} becomes the host when you leave.
        </ConfirmDialog>
      )}
    </section>
  )
}

/* ---- settings ---- */

const CONTROL = { options: ['everyone', 'host'], labels: { everyone: 'Everyone', host: 'Host only' } }
const STALL = { options: ['pause_once', 'never', 'always'], labels: { pause_once: 'Pause once', never: 'Never', always: 'Always' } }
const ACCESS = { options: ['open', 'closed', 'hidden'], labels: { open: 'Open', closed: 'Closed', hidden: 'Hidden' } }

/** A slider that keeps its own value while it is dragged and tells the room once it rests. */
function RoomSlider({ label, value, min, max, unit, disabled, onCommit }: { label: string; value: number; min: number; max: number; unit?: string; disabled: boolean; onCommit: (v: number) => void }) {
  const [own, setOwn] = useState<number>()
  const timer = useRef(0)
  useEffect(() => () => window.clearTimeout(timer.current), [])
  return (
    <Slider label={label} value={own ?? value} min={min} max={max} unit={unit} disabled={disabled} onChange={(v) => {
      setOwn(v)
      window.clearTimeout(timer.current)
      timer.current = window.setTimeout(() => { onCommit(v); setOwn(undefined) }, 300)
    }} />
  )
}

function SettingsView({ onBack }: { onBack: () => void }) {
  const lounge = useLounge()!
  const room = lounge.room!
  const s = room.settings
  const me = findMe(lounge.members, lounge.memberId)
  const like = isHostLike(room, me)
  const imHost = !!me && isHost(room, me)
  const [name, setName] = useState(s.name)
  const [seen, setSeen] = useState(s.name)
  if (s.name !== seen) { setSeen(s.name); setName(s.name) }
  const set = (settings: Partial<Settings>) => lounge.send({ t: 'set_settings', ...settings })
  const saveName = () => { const t = name.trim(); if (t && t !== s.name) set({ name: t }) }

  return (
    <section className="lg-view" aria-label="Room settings">
      <Head title="Settings" onBack={onBack} />
      {!like && <p className="lg-hint">Only the host can change these.</p>}
      <div className="lg-fields">
        <div className="lg-field"><span>Name</span>
          <TextInput aria-label="Name" value={name} maxLength={40} readOnly={!like} onChange={(e) => setName(e.target.value)} onBlur={saveName} onKeyDown={(e) => { if (isCommitEnter(e)) saveName() }} />
        </div>
        <div className="lg-field"><span>Control</span>
          <Segmented label="Control" options={CONTROL.options} labels={CONTROL.labels} value={s.control} disabled={!like} onChange={(v) => set({ control: v as Settings['control'] })} /></div>
        <div className="lg-field"><span>When someone stalls</span>
          <Segmented label="When someone stalls" options={STALL.options} labels={STALL.labels} value={s.stall_policy} disabled={!like} onChange={(v) => set({ stall_policy: v as Settings['stall_policy'] })} /></div>
        <Switch label="Play the next episode" checked={s.auto_next} disabled={!like} onChange={(v) => set({ auto_next: v })} />
        <div className="lg-field"><span>Access</span>
          <Segmented label="Access" options={ACCESS.options} labels={ACCESS.labels} value={s.access} disabled={!like} onChange={(v) => set({ access: v as Settings['access'] })} /></div>
        <RoomSlider label="Member limit" value={s.max_members} min={2} max={16} disabled={!like} onCommit={(v) => set({ max_members: v })} />
        <RoomSlider label="Wait time" value={Math.round(s.gate_timeout_ms / 1000)} min={3} max={30} unit=" s" disabled={!like} onCommit={(v) => set({ gate_timeout_ms: v * 1000 })} />
      </div>
      {like && (
        <>
          <h3 className="lg-sub">Members</h3>
          <ul className="lg-members" aria-label="Manage members">
            {lounge.members.map((m) => {
              const self = !!me && sameId(m.id, me.id)
              const targetHost = isHost(room, m)
              return (
                <MemberRow key={String(m.id)} m={m}>
                  {!self && (
                    <span className="lg-acts">
                      {(imHost || !targetHost) && <button type="button" className="btn" aria-label={`Remove ${m.name}`} onClick={() => lounge.send({ t: 'kick', member: m.id })}>Remove</button>}
                      {imHost && m.connected && <button type="button" className="btn" aria-label={`Make ${m.name} the host`} onClick={() => lounge.send({ t: 'transfer', member: m.id })}>Make host</button>}
                      {!imHost && !targetHost && m.connected && m.own_access && <button type="button" className="btn" aria-label={`Give ${m.name} the acting role`} onClick={() => lounge.send({ t: 'transfer_acting', member: m.id })}>Give role</button>}
                    </span>
                  )}
                </MemberRow>
              )
            })}
          </ul>
        </>
      )}
    </section>
  )
}

/* ---- invite ---- */

function InviteView({ onBack }: { onBack: () => void }) {
  const lounge = useLounge()!
  const session = useLoungeSession()
  const id = session.entered?.id
  const [find, setFind] = useState('')
  const [sent, setSent] = useState<string[]>([])
  const [ask, setAsk] = useState<LoungeInvitable | null>(null)
  const people = useInvitable(id)
  const shown = (people.data ?? []).filter((u) => u.name.toLowerCase().includes(find.trim().toLowerCase()))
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
    <section className="lg-view" aria-label="Invite">
      <Head title="Invite" onBack={onBack} />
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
      {ask && (
        <ConfirmDialog layer="page" title="Share this title?" confirmLabel="Share" onCancel={() => setAsk(null)} onConfirm={() => invite(ask, true)}>
          {ask.name} can't access this title. Share it for this room?
        </ConfirmDialog>
      )}
    </section>
  )
}
