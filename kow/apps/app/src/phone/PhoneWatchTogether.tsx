import type { NavigateFunction } from 'react-router'
import { useLocation, useNavigate } from 'react-router'
import { WatchTogetherIcon, slideTo } from '@kow/shared'
import { useWatchTogetherEnabled, useWatchTogetherPlace } from '../watch-together/enabled'
import { useWatchTogether } from '../watch-together/useWatchTogether'

/** Close the Watch Together page: back in history when it was opened from inside the app, else to Home. */
export function closeWatchTogether(navigate: NavigateFunction) {
  if ((window.history.state?.idx ?? 0) > 0) navigate(-1)
  else void slideTo(navigate, '/', 'fade')
}

/** The Watch Together button in the phone top bar, left of the account button. It shows only while Watch Together is on
    and placed in the top bar. On the Watch Together page it stays, marked as the current page, and closes the page. */
export function PhoneWatchTogetherButton() {
  const navigate = useNavigate()
  const { pathname } = useLocation()
  const on = useWatchTogetherEnabled()
  const place = useWatchTogetherPlace()
  const inRoom = !!useWatchTogether()?.room
  if (!on || place !== 'top') return null
  const here = pathname === '/watch-together'
  return (
    <button type="button" className="account-btn ph-watch-together-btn" data-material="control" aria-label={inRoom ? 'Watch Together, in a room' : 'Watch Together'} aria-current={here ? 'page' : undefined}
      onClick={() => { if (here) closeWatchTogether(navigate); else void slideTo(navigate, '/watch-together', 'fade') }}>
      <WatchTogetherIcon />
      {inRoom && <span className="ph-live" aria-hidden="true" />}
    </button>
  )
}
