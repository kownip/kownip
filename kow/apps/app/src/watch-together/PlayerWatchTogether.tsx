// What the room adds to the full player: who is here, what changed, the questions moss asks, and the waiting screen.
import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from 'react'
import { Avatar, useCountdown, usePhone } from '@kow/shared'
import { useItemTitle } from '../queries/watchTogether'
import { UP_NEXT_SECS, UpNextPill } from '../player/UpNextPrompt'
import type { EpisodeTarget } from '../player/upNext'
import { canControl, diffNotices, roomErrorText, type Snapshot, findMe, isHostLike, upNextSeconds, markOf, MARK_LABEL, namesOf, promptQueue, joinNames, sameId, type PromptKind } from './roster'
import type { Member } from './protocol'
import { useWatchTogether, type WatchTogether } from './useWatchTogether'
import './PlayerWatchTogether.css'

const SHOWN = 4
const NOTICE_MS = 4000
const DRIFT_COUNTDOWN_S = 5

/** Decorative faces for the interactive Watch Together button in the player header. */
export function MemberFaces({ members, room }: { members: Member[]; room: NonNullable<WatchTogether['room']> }) {
  const shown = members.slice(0, SHOWN)
  const more = members.length - shown.length
  return (
    <span className="wt-player-faces" aria-hidden="true">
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
export function MemberStrip({ members, room }: { members: Member[]; room: NonNullable<WatchTogether['room']> }) {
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
  const watchTogether = useWatchTogether()
  const [line, setLine] = useState<{ text: string } | null>(null) // a new object for each notice: its time starts again
  const members = watchTogether?.members
  const room = watchTogether?.room ?? null
  const problem = watchTogether?.problem
  // `not_shareable` answers the host's "Share with them" here; the title page shows the other answers to its own choice.
  const [answered, setAnswered] = useState<WatchTogether['problem']>(null)
  if (problem && problem !== answered) {
    setAnswered(problem)
    const text = problem.code === 'not_shareable' ? roomErrorText(problem.code) : null
    if (text) setLine({ text })
  }
  const [last, setLast] = useState<Snapshot>({ members: members ?? [], room })
  if (members && (members !== last.members || room !== last.room)) {
    setLast({ members, room })
    const lines = diffNotices(last, { members, room }, watchTogether?.memberId ?? null)
    if (lines.length) setLine({ text: lines.join(' · ') })
  }
  useEffect(() => {
    if (!line) return
    const t = window.setTimeout(() => setLine(null), NOTICE_MS)
    return () => window.clearTimeout(t)
  }, [line])
  return line ? <div className="kow-glass kow-glass--toast pl-notice" data-material="toast" role="status">{line.text}</div> : null
}

function DriftPrompt({ watchTogether }: { watchTogether: WatchTogether }) {
  // The first answer counts, the countdown's or the person's: the prompt can stay a moment after it.
  const [answered, setAnswered] = useState(false)
  const answer = (a: 'sync' | 'stay') => { if (!answered) { setAnswered(true); watchTogether.answerPrompt(a) } }
  const left = useCountdown(DRIFT_COUNTDOWN_S, () => answer('sync'), !answered)
  const secs = Math.round(Math.abs(watchTogether.drift ?? 0) / 1000)
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="You are out of sync">
      <p>You are {secs} s {watchTogether.drift && watchTogether.drift < 0 ? 'ahead of' : 'behind'} the room.</p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={() => answer('sync')}>Sync now ({left})</button>
        <button type="button" className="btn" onClick={() => answer('stay')}>Stay here</button>
      </div>
    </div>
  )
}

function JoinPrompt({ watchTogether }: { watchTogether: WatchTogether }) {
  const who = watchTogether.joinPrompt ?? []
  const names = joinNames(who.map((m) => m.name))
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Someone joined">
      <p>{names} joined the room.</p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={() => { who.forEach((m) => watchTogether.send({ t: 'wait_for', member: m.id })); watchTogether.dismissJoinPrompt() }}>Wait for them</button>
        <button type="button" className="btn" onClick={watchTogether.dismissJoinPrompt}>Keep playing</button>
      </div>
    </div>
  )
}

/** The next episode starts in a few seconds. Anyone sees it; only who may control playback can answer. */
function NextPrompt({ watchTogether, note, target }: { watchTogether: WatchTogether; note?: string; target?: EpisodeTarget }) {
  const room = watchTogether.room!
  const me = findMe(watchTogether.members, watchTogether.memberId)
  const [secs, setSecs] = useState(() => upNextSeconds(room, watchTogether.serverNow()) ?? 0)
  const [totalSecs] = useState(() => Math.max(UP_NEXT_SECS, secs))
  useEffect(() => {
    const tick = () => setSecs(upNextSeconds(room, watchTogether.serverNow()) ?? 0)
    tick()
    const t = window.setInterval(tick, 1000)
    return () => window.clearInterval(t)
  }, [room, watchTogether])
  const may = canControl(room, me)
  // The room's next title comes from the queue or the suggestions: a movie as often as an episode.
  const title = useItemTitle(room.up_next?.item_id).data ?? undefined
  return (
    <UpNextPill secs={secs} totalSecs={totalSecs} target={target} title={title} label={target ? 'Next episode' : title ? `Up next: ${title}` : 'Up next'} note={note}
      disabled={!may && 'Only the host can do this'}
      onPlay={() => watchTogether.send({ t: 'next_now' })}
      onCancel={() => watchTogether.send({ t: 'cancel_next' })} />
  )
}

/** The room's Up Next countdown on the Watch Together page's player (the stage), with Play now and Cancel. */
export function StageUpNext() {
  const watchTogether = useWatchTogether()
  if (!watchTogether?.room || watchTogether.room.up_next?.at === undefined) return null
  return <NextPrompt watchTogether={watchTogether} />
}

/** This member is on their own after being out of sync for too long. Rejoin catches up with the room again. */
function CatchUpPrompt({ watchTogether }: { watchTogether: WatchTogether }) {
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="On your own">
      <p>Catching up on your own.</p>
      <div className="pl-prompt-row">
        <button type="button" className="btn primary" onClick={() => watchTogether.send({ t: 'rejoin_gate' })}>Rejoin the room</button>
      </div>
    </div>
  )
}

/** The host's question after choosing a title that some members cannot open. */
function ItemSharePrompt({ watchTogether }: { watchTogether: WatchTogether }) {
  const p = watchTogether.sharePrompt!
  const title = useItemTitle(p.item_id).data
  const names = joinNames(p.users.map((u) => u.name))
  const answer = (choice: 'share' | 'without' | 'stop') => { watchTogether.send({ t: 'next_decision', choice }); watchTogether.dismissSharePrompt() }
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

function SharePrompt({ watchTogether }: { watchTogether: WatchTogether }) {
  const p = watchTogether.sharePrompt!
  const ids = p.users.map((u) => u.user_id)
  const names = joinNames(p.users.map((u) => u.name))
  const done = () => watchTogether.dismissSharePrompt()
  if (p.kind === 'item') return <ItemSharePrompt watchTogether={watchTogether} />
  if (p.kind === 'next') {
    return (
      <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Next episode">
        <p>{names || 'Some members'} cannot see the next episode.</p>
        <div className="pl-prompt-row">
          {p.shareable && <button type="button" className="btn primary" onClick={() => { watchTogether.send({ t: 'next_decision', choice: 'share' }); done() }}>Share it</button>}
          <button type="button" className="btn" onClick={() => { watchTogether.send({ t: 'next_decision', choice: 'without' }); done() }}>Go without them</button>
          <button type="button" className="btn" onClick={() => { watchTogether.send({ t: 'next_decision', choice: 'stop' }); done() }}>Stop here</button>
        </div>
      </div>
    )
  }
  return (
    <div className="kow-glass kow-glass--sheet pl-prompt" data-material="sheet" role="alertdialog" aria-label="Share this title">
      <p>{names || 'Someone'} wants to join and cannot see this title.</p>
      <div className="pl-prompt-row">
        {p.shareable && <button type="button" className="btn primary" onClick={() => { ids.forEach((id) => watchTogether.send({ t: 'share_decision', user_id: id, allow: true })); done() }}>Share it</button>}
        <button type="button" className="btn" onClick={() => { ids.forEach((id) => watchTogether.send({ t: 'share_decision', user_id: id, allow: false })); done() }}>Do not share</button>
      </div>
    </div>
  )
}

/** Prompts one at a time. Share and join questions go to the host or acting host; Up Next, catching up and drift go to everyone. */
export function PromptQueue({ watchTogether, upNextNote, upNextTarget }: { watchTogether: WatchTogether; upNextNote?: string; upNextTarget?: EpisodeTarget }) {
  const me = findMe(watchTogether.members, watchTogether.memberId)
  const like = !!watchTogether.room && isHostLike(watchTogether.room, me)
  const everyone: PromptKind[] = ['drift', 'next', 'catchup']
  const queue: PromptKind[] = promptQueue({
    ...watchTogether,
    upNext: watchTogether.room?.up_next?.at !== undefined,
    catchUp: me?.gate === 'catch_up',
  }).filter((k) => everyone.includes(k) || like)
  const first = queue[0]
  if (first === 'next') return <NextPrompt watchTogether={watchTogether} note={upNextNote} target={upNextTarget} />
  if (first === 'catchup') return <CatchUpPrompt watchTogether={watchTogether} />
  if (first === 'share') return <SharePrompt watchTogether={watchTogether} />
  if (first === 'join') return <JoinPrompt watchTogether={watchTogether} />
  if (first === 'drift') return <DriftPrompt watchTogether={watchTogether} />
  return null
}

/** Shown while the room waits on other members: who it waits for, and a way for the host to go on.
    Skipped when the room is only waiting on this device (the local buffering spinner already shows it). */
function WaitingScreen({ watchTogether }: { watchTogether: WatchTogether }) {
  const room = watchTogether.room!
  const me = findMe(watchTogether.members, watchTogether.memberId)
  const self = room.waiting_on.some((id) => sameId(id, watchTogether.memberId))
  if (self) return null
  const who = namesOf(room.waiting_on, watchTogether.members)
  return (
    <div className="kow-glass kow-glass--sheet pl-waiting" data-material="sheet" role="status">
      <p>{who.length ? `Waiting for ${joinNames(who)}…` : 'Waiting…'}</p>
      {isHostLike(room, me) && <button type="button" className="btn primary" onClick={() => watchTogether.send({ t: 'resume_now' })}>Resume now</button>}
    </div>
  )
}

/** Everything the room puts over the picture: anchored beneath the Watch Together pill on desktop, and centred in the upper
    middle of the screen on mobile so it never clips off the edge. Renders nothing when there is no room. */
/** `upNextNote`: which episodes before the room's next one are not in the library, from the stream's answer. */
export function PlayerWatchTogether({ upNextNote, upNextTarget }: { upNextNote?: string; upNextTarget?: EpisodeTarget }) {
  const watchTogether = useWatchTogether()
  const phone = usePhone()
  const stack = useRef<HTMLDivElement>(null)
  const [at, setAt] = useState<CSSProperties>()

  useLayoutEffect(() => {
    if (phone) return
    const place = () => {
      const host = stack.current?.closest('.pl')
      const pill = host?.querySelector<HTMLElement>('.pl-head .wt-btn--player')
      if (!host || !pill) return
      const hr = host.getBoundingClientRect()
      const pr = pill.getBoundingClientRect()
      if (!hr.width || !pr.width) return
      const right = Math.max(12, Math.round(hr.right - pr.right))
      const maxWidth = Math.max(200, Math.round(hr.width - right - 12))
      setAt({
        top: Math.max(58, Math.round(pr.bottom - hr.top + 8)),
        right,
        maxWidth: Math.min(340, maxWidth),
      })
    }
    place()
    window.addEventListener('resize', place)
    return () => window.removeEventListener('resize', place)
  }, [phone, watchTogether?.room, watchTogether?.pending])

  if (!watchTogether) return null
  const stackStyle = phone ? undefined : at
  if (watchTogether.pending) {
    return (
      <div ref={stack} className="pl-watch-together-stack" style={stackStyle}>
        <div className="kow-glass kow-glass--sheet pl-waiting" data-material="sheet" role="status"><p>Waiting for the host to share this title with you.</p></div>
      </div>
    )
  }
  if (!watchTogether.room) return null
  return (
    <div ref={stack} className="pl-watch-together-stack" style={stackStyle}>
      <Notices />
      {watchTogether.room.phase === 'waiting' && <WaitingScreen watchTogether={watchTogether} />}
      <PromptQueue watchTogether={watchTogether} upNextNote={upNextNote} upNextTarget={upNextTarget} />
      {(watchTogether.mutedFallback || watchTogether.cannotSync) && (
        <button type="button" className="kow-glass kow-glass--toast pl-tap" data-material="toast" onClick={watchTogether.userGesture}>
          {watchTogether.cannotSync ? 'Tap to sync with the room' : 'Tap to unmute'}
        </button>
      )}
    </div>
  )
}
