// `#/lounge/:code`: a link to a room. It shows the room, and joins on one tap.
import { useEffect, useEffectEvent, useState } from 'react'
import { useNavigate, useParams } from 'react-router'
import { useQuery } from '@tanstack/react-query'
import { ApiError } from '@kow/shared'
import { Frame } from '../search/SearchPages'
import { LOUNGE_KEYS, previewLounge } from '../queries/lounges'
import { joinErrorText } from './roster'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'
import './LoungeWidget.css'

export function JoinPage() {
  const { code = '' } = useParams()
  const navigate = useNavigate()
  const session = useLoungeSession()
  const lounge = useLounge()
  const preview = useQuery({ queryKey: [...LOUNGE_KEYS.preview, code], queryFn: () => previewLounge(code) })
  const trying = !!session.entered
  const [kept, setKept] = useState<string | null>(null)
  const error = lounge?.error ?? null
  // The text of a failed join is kept here, because leaving the session clears the error in the room.
  const [seen, setSeen] = useState<string | null>(null)
  if (error !== seen) { setSeen(error); if (error) setKept(error) }
  const failure = error || kept ? joinErrorText(error ?? kept!) : preview.error ? joinErrorText(preview.error instanceof ApiError ? preview.error.code : 'unknown') : null
  // Once the room answers, the page is done: the player opens on top of it (LoungeBridge).
  const welcomed = !!lounge?.room
  useEffect(() => { if (welcomed) void navigate('/', { replace: true }) }, [welcomed, navigate])
  // A failed join closes the socket; leave the session so the person can try again.
  const leave = useEffectEvent(() => session.exit())
  useEffect(() => { if (error) leave() }, [error])

  return (
    <Frame title="Join a Lounge Room">
      <div className="lg-join" aria-live="polite">
        {preview.isPending && <p className="lg-note" role="status">Looking for the room…</p>}
        {failure && <p className="lg-note" role="alert">{failure}</p>}
        {preview.data && (
          <section className="lg-view" aria-label={preview.data.name}>
            <h2>{preview.data.name}</h2>
            <p className="lg-title">{preview.data.item?.title ?? 'No title yet'}</p>
            <p className="lg-note">{preview.data.host.name} · {preview.data.member_count} {preview.data.member_count === 1 ? 'member' : 'members'}</p>
            {lounge?.pending
              ? <p className="lg-note" role="status">Waiting for the host to share this title with you.</p>
              : <button type="button" className="btn primary" disabled={trying && !error} onClick={() => { setKept(null); session.enter({ id: preview.data.id, code }) }}>{trying && !error ? 'Joining…' : 'Join room'}</button>}
          </section>
        )}
        <button type="button" className="btn" onClick={() => { session.exit(); void navigate('/') }}>Back to home</button>
      </div>
    </Frame>
  )
}
