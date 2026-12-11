// What the room adds to the full player: who is here, what changed, the questions moss asks, and the waiting screen.
import { useEffect, useState } from 'react'
import { Avatar, useCountdown } from '@kow/shared'
import { useItemTitle } from '../queries/lounges'
import { canControl, diffNotices, roomErrorText, type Snapshot, findMe, isHostLike, upNextSeconds, markOf, MARK_LABEL, namesOf, promptQueue, joinNames, sameId, type PromptKind } from './roster'
import type { Member } from './protocol'
import { useLounge, type Lounge } from './useLounge'
import './PlayerLounge.css'

const SHOWN = 4
const NOTICE_MS = 4000
const DRIFT_COUNTDOWN_S = 5

/** Decorative faces for the interactive Lounge button in the player header. */
export function MemberFaces({ members, room }: { members: Member[]; room: NonNullable<Lounge['room']> }) {
  const shown = members.slice(0, SHOWN)
  const more = members.length - shown.length
  return (
    <span className="lg-player-faces" aria-hidden="true">
      {shown.map((m) => {
        const mark = markOf(m, room)
        return (
          <span key={String(m.id)} className="pl-member" data-mark={mark === 'sync' ? undefined : mark}>
            <Avatar name={m.name} />
          </span>
        )
      })}
      {more > 0 && <span className="pl-member pl-more">+{more}</span>}
    </span>
  )
}

/** The members in a row: four faces, then "+N". A mark shows as a dot with the reason in the label. */
export function MemberStrip({ members, room }: { members: Member[]; room: NonNullable<Lounge['room']> }) {
  const shown = members.slice(0, SHOWN)
  const more = members.length - shown.length
  return (
    <ul className="pl-members" aria-label="Members">
      {shown.map((m) => {
        const mark = markOf(m, room)
        return (
          <li key={String(m.id)} className="pl-member" data-mark={mark === 'sync' ? undefined : mark} title={`${m.name}${mark === 'sync' ? '' : `, ${MARK_LABEL[mark]}`}`}>
            <Avatar name={m.name} />
            <span className="pl-sr">{m.name}{mark === 'sync' ? '' : `, ${MARK_LABEL[mark]}`}</span>
          </li>
        )
      })}
      {more > 0 && <li className="pl-member pl-more" aria-label={`${more} more`}>+{more}</li>}
    </ul>
  )
}

/** One short line at a time for joins, leaves and play state, each gone after a few seconds. */
function Notices() {
  const lounge = useLounge()
  const [line, setLine] = useState<{ text: string } | null>(null) // a new object for each notice: its time starts again
  const members = lounge?.members
  const room = lounge?.room ?? null
  const problem = lounge?.problem
  // `not_shareable` answers the host's "Share with them" here; the title page shows the other answers to its own choice.
  const [answered, setAnswered] = useState<Lounge['problem']>(null)
  if (problem && problem !== answered) {
    setAnswered(problem)
    const text = problem.code === 'not_shareable' ? roomErrorText(problem.code) : null
    if (text) setLine({ text })
  }
  const [last, setLast] = useState<Snapshot>({ members: members ?? [], room })
  if (members && (members !== last.members || room !== last.room)) {
    setLast({ members, room })
    const lines = diffNotices(last, { members, room }, lounge?.memberId ?? null)
    if (lines.length) setLine({ text: lines.join(' · ') })
  }
  useEffect(() => {
    if (!line) return
    const t = window.setTimeout(() => setLine(null), NOTICE_MS)
    return () => window.clearTimeout(t)
  }, [line])
  return line ? <div className="kow-glass kow-glass--toast pl-notice" data-material="toast" role="status">{line.text}</div> : null
}

function DriftPrompt({ lounge }: { lounge: Lounge }) {
  // The first answer counts, the countdown's or the person's: the prompt can stay a moment after it.
  const [answered, setAnswered] = useState(false)
  const answer = (a: 'sync' | 'stay') => { if (!answered) { setAnswered(true); lounge.answerPrompt(a) } }
  const left = useCountdown(DRIFT_COUNTDOWN_S, () => answer('sync'), !answered)
  const secs = Math.round(Math.abs(lounge.drift ?? 0) / 1000)
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="You are out of sync">
      <p>You are {secs} s {lounge.drift && lounge.drift < 0 ? 'ahead of' : 'behind'} the room.</p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={() => answer('sync')}>Sync now ({left})</button>
        <button type="button" className="btn" onClick={() => answer('stay')}>Stay here</button>
      </div>
    </div>
  )
}

function JoinPrompt({ lounge }: { lounge: Lounge }) {
  const who = lounge.joinPrompt ?? []
  const names = joinNames(who.map((m) => m.name))
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Someone joined">
      <p>{names} joined the room.</p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={() => { who.forEach((m) => lounge.send({ t: 'wait_for', member: m.id })); lounge.dismissJoinPrompt() }}>Wait for them</button>
        <button type="button" className="btn" onClick={lounge.dismissJoinPrompt}>Keep playing</button>
      </div>
    </div>
  )
}

/** The next episode starts in a few seconds. Anyone sees it; only who may control playback can answer. */
function NextPrompt({ lounge, note }: { lounge: Lounge; note?: string }) {
  const room = lounge.room!
  const me = findMe(lounge.members, lounge.memberId)
  const [secs, setSecs] = useState(() => upNextSeconds(room, lounge.serverNow()) ?? 0)
  useEffect(() => {
    const tick = () => setSecs(upNextSeconds(room, lounge.serverNow()) ?? 0)
    tick()
    const t = window.setInterval(tick, 1000)
    return () => window.clearInterval(t)
  }, [room, lounge])
  const may = canControl(room, me)
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Up next">
      {note && <p>{note}</p>}
      <p>Next episode in {secs} s.</p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" disabled={!may} title={may ? undefined : 'Only the host can do this'} onClick={() => lounge.send({ t: 'next_now' })}>Play now</button>
        <button type="button" className="btn" disabled={!may} title={may ? undefined : 'Only the host can do this'} onClick={() => lounge.send({ t: 'cancel_next' })}>Cancel</button>
      </div>
    </div>
  )
}

/** This member is on their own after being out of sync for too long. Rejoin catches up with the room again. */
function CatchUpPrompt({ lounge }: { lounge: Lounge }) {
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="On your own">
      <p>Catching up on your own.</p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={() => lounge.send({ t: 'rejoin_gate' })}>Rejoin the room</button>
      </div>
    </div>
  )
}

/** The host's question after choosing a title that some members cannot open. */
function ItemSharePrompt({ lounge }: { lounge: Lounge }) {
  const p = lounge.sharePrompt!
  const title = useItemTitle(p.item_id).data
  const names = joinNames(p.users.map((u) => u.name))
  const answer = (choice: 'share' | 'without' | 'stop') => { lounge.send({ t: 'next_decision', choice }); lounge.dismissSharePrompt() }
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Share this title">
      <p>{names || 'Some members'} can't access {title ? <i>{title}</i> : 'this title'}.</p>
      <div className="pl-prompt-row">
        {p.shareable && <button type="button" className="btn primary" onClick={() => answer('share')}>Share with them</button>}
        <button type="button" className="btn" onClick={() => answer('without')}>Continue without them</button>
        <button type="button" className="btn" onClick={() => answer('stop')}>Cancel</button>
      </div>
    </div>
  )
}

function SharePrompt({ lounge }: { lounge: Lounge }) {
  const p = lounge.sharePrompt!
  const ids = p.users.map((u) => u.user_id)
  const names = joinNames(p.users.map((u) => u.name))
  const done = () => lounge.dismissSharePrompt()
  if (p.kind === 'item') return <ItemSharePrompt lounge={lounge} />
  if (p.kind === 'next') {
    return (
      <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Next episode">
        <p>{names || 'Some members'} cannot see the next episode.</p>
        <div className="pl-prompt-row">
          {p.shareable && <button type="button" className="btn primary" onClick={() => { lounge.send({ t: 'next_decision', choice: 'share' }); done() }}>Share it</button>}
          <button type="button" className="btn" onClick={() => { lounge.send({ t: 'next_decision', choice: 'without' }); done() }}>Go without them</button>
          <button type="button" className="btn" onClick={() => { lounge.send({ t: 'next_decision', choice: 'stop' }); done() }}>Stop here</button>
        </div>
      </div>
    )
  }
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Share this title">
      <p>{names || 'Someone'} wants to join and cannot see this title.</p>
      <div className="pl-prompt-row">
        {p.shareable && <button type="button" className="btn primary" onClick={() => { ids.forEach((id) => lounge.send({ t: 'share_decision', user_id: id, allow: true })); done() }}>Share it</button>}
        <button type="button" className="btn" onClick={() => { ids.forEach((id) => lounge.send({ t: 'share_decision', user_id: id, allow: false })); done() }}>Do not share</button>
      </div>
    </div>
  )
}

/** Prompts one at a time. Share and join questions go to the host or acting host; Up Next, catching up and drift go to everyone. */
export function PromptQueue({ lounge, upNextNote }: { lounge: Lounge; upNextNote?: string }) {
  const me = findMe(lounge.members, lounge.memberId)
  const like = !!lounge.room && isHostLike(lounge.room, me)
  const everyone: PromptKind[] = ['drift', 'next', 'catchup']
  const queue: PromptKind[] = promptQueue({
    ...lounge,
    upNext: lounge.room?.up_next?.at !== undefined,
    catchUp: me?.gate === 'catch_up',
  }).filter((k) => everyone.includes(k) || like)
  const first = queue[0]
  if (first === 'next') return <NextPrompt lounge={lounge} note={upNextNote} />
  if (first === 'catchup') return <CatchUpPrompt lounge={lounge} />
  if (first === 'share') return <SharePrompt lounge={lounge} />
  if (first === 'join') return <JoinPrompt lounge={lounge} />
  if (first === 'drift') return <DriftPrompt lounge={lounge} />
  return null
}

/** Shown while the room waits: who it waits for, and a way for the host to go on. */
function WaitingScreen({ lounge }: { lounge: Lounge }) {
  const room = lounge.room!
  const me = findMe(lounge.members, lounge.memberId)
  const who = namesOf(room.waiting_on, lounge.members)
  const self = room.waiting_on.some((id) => sameId(id, lounge.memberId))
  return (
    <div className="kow-glass kow-glass--sheet pl-waiting" data-material="sheet" role="status">
      <p>{self ? 'The room is waiting for you.' : who.length ? `Waiting for ${joinNames(who)}…` : 'Waiting…'}</p>
      {isHostLike(room, me) && !self && <button type="button" className="btn primary" onClick={() => lounge.send({ t: 'resume_now' })}>Resume now</button>}
    </div>
  )
}

/** Everything the room puts over the picture. Renders nothing when there is no room. */
/** `upNextNote`: which episodes before the room's next one are not in the library, from the stream's answer. */
export function PlayerLounge({ upNextNote }: { upNextNote?: string }) {
  const lounge = useLounge()
  if (!lounge) return null
  if (lounge.pending) return <div className="kow-glass kow-glass--sheet pl-waiting" data-material="sheet" role="status"><p>Waiting for the host to share this title with you.</p></div>
  if (!lounge.room) return null
  return (
    <>
      <Notices />
      {lounge.room.phase === 'waiting' && <WaitingScreen lounge={lounge} />}
      <PromptQueue lounge={lounge} upNextNote={upNextNote} />
      {(lounge.mutedFallback || lounge.cannotSync) && (
        <button type="button" className="kow-glass kow-glass--toast pl-tap" data-material="toast" onClick={lounge.userGesture}>
          {lounge.cannotSync ? 'Tap to sync with the room' : 'Tap to unmute'}
        </button>
      )}
    </>
  )
}
