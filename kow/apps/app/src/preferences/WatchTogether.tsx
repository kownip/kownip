// The Watch Together switch and the placement choice in Preferences. Turning it off in a room asks first, then leaves the room.
import { useState } from 'react'
import { ConfirmDialog, Segmented, Switch } from '@kow/shared'
import { setWatchTogetherEnabled, setWatchTogetherPlace, useWatchTogetherEnabled, useWatchTogetherPlace, useUserKey } from '../watch-together/enabled'
import { leaveHandover } from '../watch-together/roster'
import { useWatchTogetherSession } from '../watch-together/session'
import { useWatchTogether } from '../watch-together/useWatchTogether'

export function WatchTogetherSwitch() {
  const user = useUserKey()
  const on = useWatchTogetherEnabled()
  const watchTogether = useWatchTogether()
  const session = useWatchTogetherSession()
  const [asking, setAsking] = useState(false)
  const room = watchTogether?.room ?? null
  const heir = room ? leaveHandover(room, watchTogether!.members, watchTogether!.memberId).heir : undefined

  const turnOff = (who: string) => {
    // Give up the membership first (a host hands the room to the heir), then close the socket.
    if (watchTogether?.room) watchTogether.send({ t: 'leave' })
    if (session.entered) session.exit()
    setWatchTogetherEnabled(who, false)
  }
  const change = (next: boolean) => {
    if (!user) return
    if (next) setWatchTogetherEnabled(user, true)
    else if (room) setAsking(true)
    else turnOff(user)
  }

  return (
    <>
      <Switch label="Watch Together" checked={on} disabled={!user} onChange={change} />
      {asking && room && (
        <ConfirmDialog layer="page" title="Turn off Watch Together?" confirmLabel="Leave and turn off" tone="danger"
          onCancel={() => setAsking(false)} onConfirm={() => { setAsking(false); if (user) turnOff(user) }}>
          You leave the room {room.name}.{heir && <> You are the host. {heir.name} becomes the host when you leave.</>}
        </ConfirmDialog>
      )}
    </>
  )
}

const OPTIONS = ['Bottom bar', 'Top bar']

/** Where Watch Together sits on a phone: a tab in the bottom bar, or a button in the top bar. */
export function WatchTogetherPlaceSetting() {
  const user = useUserKey()
  const place = useWatchTogetherPlace()
  return (
    <Segmented label="Watch Together placement" options={OPTIONS} value={place === 'top' ? 'Top bar' : 'Bottom bar'} disabled={!user}
      onChange={(label) => { if (user) setWatchTogetherPlace(user, label === 'Top bar' ? 'top' : 'bottom') }} />
  )
}

