import { useEffect, useState, type ReactNode, type Ref } from 'react'
import { MovieIcon, OpenPlayerIcon } from '@kow/shared'
import { isHostLike, findMe, hostOf, noTitle, positionNow, stateLine } from '../roster'
import { Still, useRoomTitle } from '../roomTitle'
import { stamp } from '../../player/time'
import { useWatchTogether } from '../useWatchTogether'

/** Moves the clock on once a second while the room plays, so the time keeps counting. */
export function useServerNow(): number {
  const watchTogether = useWatchTogether()
  const [now, setNow] = useState(() => watchTogether?.serverNow() ?? 0)
  const playing = watchTogether?.room?.phase === 'playing'
  useEffect(() => {
    if (!watchTogether) return
    const tick = () => setNow(watchTogether.serverNow())
    tick()
    if (!playing) return
    const t = window.setInterval(tick, 1000)
    return () => window.clearInterval(t)
  }, [watchTogether, playing])
  return now
}

const PHASE_WORD = { playing: 'Playing', paused: 'Paused', waiting: 'Waiting', ended: 'Ended', idle: 'No title' } as const

/** An icon button of the panel: its name is the tooltip and the accessible name. */
export function IconAct({ label, onClick, tone, disabled, children, ref }: { label: string; onClick: () => void; tone?: 'danger'; disabled?: boolean; children: ReactNode; ref?: Ref<HTMLButtonElement> }) {
  return <button ref={ref} type="button" className="icon-btn wt-act" data-tone={tone} aria-label={label} title={label} disabled={disabled} onClick={onClick}>{children}</button>
}

export function NowPlaying({ onOpen }: { onOpen?: () => void }) {
  const watchTogether = useWatchTogether()!
  const room = watchTogether.room!
  const title = useRoomTitle()
  const now = useServerNow()
  const parts = title.parts
  const at = positionNow(room, now)
  const length = title.info?.durationMs ? title.info.durationMs / 1000 : 0
  const shown = length ? Math.min(at, length) : at
  const word = !watchTogether.connected ? 'Reconnecting…' : room.phase === 'waiting' ? stateLine(room, watchTogether.members, now) : PHASE_WORD[room.phase]
  const line = parts?.season !== undefined ? [`S${parts.season}`, `E${parts.episode}`, parts.episodeTitle].filter(Boolean).join(' · ') : null
  return (
    // The whole card opens the player; the icon button is the way in for the keyboard.
    <div className="wt-now" data-material="well" data-open={onOpen ? '' : undefined} onClick={onOpen} role="presentation">
      <Still srcs={title.info?.stills} className="wt-now-still" />
      <div className="wt-now-main">
        <span className="wt-now-label" role="status">Now playing · {word}</span>
        <b className="wt-now-show">{parts?.show ?? title.ref?.title ?? ''}</b>
        {line && <span className="wt-now-ep">{line}</span>}
      </div>
      {onOpen && <IconAct label="Open player" onClick={() => onOpen()}><OpenPlayerIcon /></IconAct>}
      <div className="wt-now-bar">
        <span className="wt-progress" aria-hidden="true"><i style={{ width: `${length ? (shown / length) * 100 : 0}%` }} /></span>
        <span className="wt-now-times"><span>{stamp(shown)}</span>{length > 0 && <span>{stamp(Math.max(0, length - shown))} left</span>}</span>
      </div>
    </div>
  )
}

export function NoTitle({ hostLike }: { hostLike: boolean }) {
  const watchTogether = useWatchTogether()!
  const host = hostOf(watchTogether.room!, watchTogether.members)
  return (
    <div className="wt-empty" data-material="pending">
      <span className="wt-empty-icon" aria-hidden="true"><MovieIcon /></span>
      <b>No title yet</b>
      {watchTogether.stoppedBy && <span className="wt-note-small" role="status">{watchTogether.stoppedBy} stopped the video</span>}
      <span className="wt-hint">{hostLike ? 'Play any title to watch it here.' : `${host?.name ?? 'The host'} picks what to watch.`}</span>
    </div>
  )
}

/** Now Playing, or the empty frame with no title. `onOpen` opens the player from the card. */
export function RoomNow({ onOpen }: { onOpen?: () => void }) {
  const watchTogether = useWatchTogether()!
  const room = watchTogether.room!
  const like = isHostLike(room, findMe(watchTogether.members, watchTogether.memberId))
  return noTitle(room) ? <NoTitle hostLike={like} /> : <NowPlaying onOpen={onOpen} />
}
