// Ties the page to the room: the player opens on the room's title and follows it to the next one, and an
// earlier room is offered again after a reload.
import { useEffect, useRef, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { usePlay } from '../player/context'
import { LOUNGE_KEYS, currentLounge, useCurrentLounge } from './api'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'

/** Opens the player whenever the room's title changes: a join, a start, a resume, or the next episode. */
export function LoungeBridge() {
  const lounge = useLounge()
  const play = usePlay()
  const client = useQueryClient()
  const item = lounge?.room ? String(lounge.room.item_id) : null
  const opened = useRef<string | null>(null)
  useEffect(() => {
    if (!item) { opened.current = null; return }
    if (opened.current === item) return
    opened.current = item
    let live = true
    void client.fetchQuery({ queryKey: LOUNGE_KEYS.current, queryFn: currentLounge, staleTime: 0 })
      .catch(() => null)
      .then((cur) => { if (live) play({ id: item, title: cur?.item.title ?? '' }) })
    return () => { live = false }
  }, [item, play, client])
  return null
}

/** "Resume Lounge Room": the user is still a member of a room this page has not entered (a reload, or another tab). */
export function ResumeCard() {
  const session = useLoungeSession()
  const current = useCurrentLounge(!session.entered)
  const [hidden, setHidden] = useState<string | null>(null)
  const room = current.data
  if (session.entered || !room || hidden === room.id) return null
  return (
    <div className="kow-glass kow-glass--toast lg-resume" data-material="toast" role="region" aria-label="Resume Lounge Room">
      <div className="lg-main"><b>Resume Lounge Room</b><span>{room.name} · {room.item.title}</span></div>
      <button type="button" className="btn primary" onClick={() => session.enter({ id: room.id })}>Resume</button>
      <button type="button" className="btn" onClick={() => setHidden(room.id)}>Not now</button>
    </div>
  )
}
