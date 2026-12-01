import type { NavigateFunction } from 'react-router'
import { useLocation, useNavigate } from 'react-router'
import { Avatar, revealFrom, useAuth } from '@kow/shared'

/** Close More: back in history when More was opened from inside the app (so the browser Back does not return to it), else
    to Home. More slides out to the right. */
export function closeMore(navigate: NavigateFunction) {
  const inApp = (window.history.state?.idx ?? 0) > 0
  revealFrom(navigate, inApp ? -1 : '/', 'close')
}

/** The account button at the right of the phone top bar: the avatar. It opens the More screen (the person, the Lounge
    card, Preferences, System, Sign out), which slides in from the right. On More it stays, marked as the current page, and closes More. */
export function PhoneAccount() {
  const navigate = useNavigate()
  const { pathname } = useLocation()
  const { state } = useAuth()
  const here = pathname === '/more'
  const user = state.status === 'signedIn' ? state.user : null
  const name = user ? user.display_name || user.username : 'Account'
  return (
    <button type="button" className="account-btn" data-material="control" aria-label="Account" aria-current={here ? 'page' : undefined}
      onClick={() => { if (here) closeMore(navigate); else revealFrom(navigate, '/more', 'open') }}>
      <Avatar name={name} />
    </button>
  )
}
