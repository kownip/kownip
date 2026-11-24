import { useEffect, useState } from 'react'
import { stamp } from '../player/time'
import { useLoungePrefs } from './prefs'
import { useLounge } from './useLounge'
import './RoomClock.css'

const TICK_MS = 250

/** The gap as text: `+120 ms` below a second, else `+1.2 s`. Plus: this device is ahead of the room. */
export function deltaText(ms: number): string {
  const sign = ms > 0 ? '+' : ms < 0 ? '−' : '±'
  const a = Math.abs(ms)
  return a < 1000 ? `${sign}${Math.round(a)} ms` : `${sign}${(a / 1000).toFixed(1)} s`
}

/** Debug readout (opt-in on each device): the room's time and this device's gap to it. Shows only where the device's
    Lounge settings put it (`place`). */
export function RoomClock({ place }: { place: 'player' | 'menu' }) {
  const lounge = useLounge()
  const prefs = useLoungePrefs()
  const on = !!lounge?.room && prefs.timePlace === place && (prefs.showRoomTime || prefs.showDelta)
  const [sample, setSample] = useState<{ roomMs: number; localMs: number } | null>(null)
  useEffect(() => {
    if (!on || !lounge) return
    const tick = () => setSample(lounge.syncSample())
    tick()
    const t = window.setInterval(tick, TICK_MS)
    return () => window.clearInterval(t)
  }, [on, lounge])
  if (!on || !sample) return null
  return (
    <span className="lg-clock" data-place={place} aria-hidden="true">
      {prefs.showRoomTime && <span className="lg-clock-room" title="Room time">Room {stamp(sample.roomMs / 1000)}</span>}
      {prefs.showDelta && <span className="lg-clock-delta" title="This device against the room (+ ahead)">{deltaText(sample.localMs - sample.roomMs)}</span>}
    </span>
  )
}
