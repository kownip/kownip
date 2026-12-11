// The Lounge pages (`#/lounge`, `#/lounge/:code`) while this user has Lounge Rooms off: a short notice and a button that
// turns it on. The page itself then shows in its place.
import type { ReactNode } from 'react'
import { useNavigate } from 'react-router'
import { Frame } from '../search/SearchPages'
import { setLoungeEnabled, useLoungeEnabled, useUserKey } from './enabled'
import './LoungeWidget.css'

export function LoungeGate({ children }: { children: ReactNode }) {
  const on = useLoungeEnabled()
  const user = useUserKey()
  const navigate = useNavigate()
  if (on) return <>{children}</>
  return (
    <Frame title="Lounge Rooms is off">
      <div className="lg-join">
        <p className="lg-note">You turned off Lounge Rooms in Preferences. Turn it on to watch together with others.</p>
        <button type="button" className="btn primary" disabled={!user} onClick={() => { if (user) setLoungeEnabled(user, true) }}>Turn on Lounge Rooms</button>
        <button type="button" className="btn" onClick={() => void navigate('/')}>Back to home</button>
      </div>
    </Frame>
  )
}
