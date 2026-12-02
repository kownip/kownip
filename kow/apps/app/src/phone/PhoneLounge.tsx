import type { NavigateFunction } from 'react-router'
import { useLocation, useNavigate } from 'react-router'
import { LoungeIcon, slideTo } from '@kow/shared'
import { useLoungeEnabled, useLoungePlace } from '../lounge/enabled'
import { useLounge } from '../lounge/useLounge'

/** Close the Lounge page: back in history when it was opened from inside the app, else to Home. */
export function closeLounge(navigate: NavigateFunction) {
  if ((window.history.state?.idx ?? 0) > 0) navigate(-1)
  else void slideTo(navigate, '/', 'fade')
}

/** The Lounge Rooms button in the phone top bar, left of the account button. It shows only while Lounge Rooms is on and
    placed in the top bar. On the Lounge page it stays, marked as the current page, and closes the page. */
export function PhoneLoungeButton() {
  const navigate = useNavigate()
  const { pathname } = useLocation()
  const on = useLoungeEnabled()
  const place = useLoungePlace()
  const inRoom = !!useLounge()?.room
  if (!on || place !== 'top') return null
  const here = pathname === '/lounge'
  return (
    <button type="button" className="account-btn ph-lounge-btn" data-material="control" aria-label={inRoom ? 'Lounge Rooms, in a room' : 'Lounge Rooms'} aria-current={here ? 'page' : undefined}
      onClick={() => { if (here) closeLounge(navigate); else void slideTo(navigate, '/lounge', 'fade') }}>
      <LoungeIcon />
      {inRoom && <span className="ph-live" aria-hidden="true" />}
    </button>
  )
}
