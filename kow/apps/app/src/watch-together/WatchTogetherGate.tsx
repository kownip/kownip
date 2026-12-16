// The Watch Together pages (`#/watch-together`, `#/watch-together/:code`) while this user has Watch Together off: a short notice and a button that
// turns it on. The page itself then shows in its place.
import type { ReactNode } from 'react'
import { useNavigate } from 'react-router'
import { Frame } from '../search/SearchPages'
import { setWatchTogetherEnabled, useWatchTogetherEnabled, useUserKey } from './enabled'
import './WatchTogetherWidget.css'

export function WatchTogetherGate({ children }: { children: ReactNode }) {
  const on = useWatchTogetherEnabled()
  const user = useUserKey()
  const navigate = useNavigate()
  if (on) return <>{children}</>
  return (
    <Frame title="Watch Together is off">
      <div className="wt-join">
        <p className="wt-note">You turned off Watch Together in Preferences. Turn it on to watch together with others.</p>
        <button type="button" className="btn primary" disabled={!user} onClick={() => { if (user) setWatchTogetherEnabled(user, true) }}>Turn on Watch Together</button>
        <button type="button" className="btn" onClick={() => void navigate('/')}>Back to home</button>
      </div>
    </Frame>
  )
}
