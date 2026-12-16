import { useEffect, useState, type ReactNode, type Ref } from 'react'
import { MovieIcon, OpenPlayerIcon } from '@kow/shared'
import { isHostLike, findMe, hostOf, noTitle, positionNow, stateLine } from '../roster'
import { Still, useRoomTitle } from '../roomTitle'
import { stamp } from '../../player/time'
import { useLounge } from '../useLounge'

/** Moves the clock on once a second while the room plays, so the time keeps counting. */
export function useServerNow(): number {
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
export function IconAct({ label, onClick, tone, disabled, children, ref }: { label: string; onClick: () => void; tone?: 'danger'; disabled?: boolean; children: ReactNode; ref?: Ref<HTMLButtonElement> }) {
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

/** Now Playing, or the empty frame with no title. `onOpen` opens the player from the card. */
export function RoomNow({ onOpen }: { onOpen?: () => void }) {
  const lounge = useLounge()!
  const room = lounge.room!
  const like = isHostLike(room, findMe(lounge.members, lounge.memberId))
  return noTitle(room) ? <NoTitle hostLike={like} /> : <NowPlaying onOpen={onOpen} />
}
