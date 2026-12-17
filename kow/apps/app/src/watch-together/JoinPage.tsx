// `#/watch-together/:code`: a link to a room. It shows the room, and joins on one tap.
import { useEffect, useEffectEvent, useState } from 'react'
import { useNavigate, useParams } from 'react-router'
import { useQuery } from '@tanstack/react-query'
import { ApiError } from '@kow/shared'
import { Frame } from '../search/SearchPages'
import { WATCH_TOGETHER_KEYS, previewWatchTogetherRoom } from '../queries/watchTogether'
import { joinErrorText } from './roster'
import { useWatchTogetherSession } from './session'
import { useWatchTogether } from './useWatchTogether'
import './WatchTogetherWidget.css'

export function JoinPage() {
  const { code = '' } = useParams()
  const navigate = useNavigate()
  const session = useWatchTogetherSession()
  const watchTogether = useWatchTogether()
  const preview = useQuery({ queryKey: [...WATCH_TOGETHER_KEYS.preview, code], queryFn: () => previewWatchTogetherRoom(code) })
  const trying = !!session.entered
  const [kept, setKept] = useState<string | null>(null)
  const error = watchTogether?.error ?? null
  // The text of a failed join is kept here, because leaving the session clears the error in the room.
  const [seen, setSeen] = useState<string | null>(null)
  if (error !== seen) { setSeen(error); if (error) setKept(error) }
  const failure = error || kept ? joinErrorText(error ?? kept!) : preview.error ? joinErrorText(preview.error instanceof ApiError ? preview.error.code : 'unknown') : null
  // Once the room answers, the page is done: the player opens on top of it (WatchTogetherBridge).
  const welcomed = !!watchTogether?.room
  useEffect(() => { if (welcomed) void navigate('/', { replace: true }) }, [welcomed, navigate])
  // A failed join closes the socket; leave the session so the person can try again.
  const leave = useEffectEvent(() => session.exit())
  useEffect(() => { if (error) leave() }, [error])

  return (
    <Frame title="Join a room">
      <div className="wt-join" aria-live="polite">
        {preview.isPending && <p className="wt-note" role="status">Looking for the room…</p>}
        {failure && <p className="wt-note" role="alert">{failure}</p>}
        {preview.data && (
          <section className="wt-view" aria-label={preview.data.name}>
            <h2>{preview.data.name}</h2>
            <p className="wt-title">{preview.data.item?.title ?? 'No title yet'}</p>
            <p className="wt-note">{preview.data.host.name} · {preview.data.member_count} {preview.data.member_count === 1 ? 'member' : 'members'}</p>
            {watchTogether?.pending
              ? <p className="wt-note" role="status">Waiting for the host to share this title with you.</p>
              : <button type="button" className="btn primary" disabled={trying && !error} onClick={() => { setKept(null); session.enter({ id: preview.data.id, code }) }}>{trying && !error ? 'Joining…' : 'Join room'}</button>}
          </section>
        )}
        <button type="button" className="btn" onClick={() => { session.exit(); void navigate('/') }}>Back to home</button>
      </div>
    </Frame>
  )
}
