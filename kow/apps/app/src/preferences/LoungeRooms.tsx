// The Lounge Rooms switch in Preferences. Turning it off in a room asks first, then leaves the room.
import { useState } from 'react'
import { ConfirmDialog, Switch } from '@kow/shared'
import { setLoungeEnabled, useLoungeEnabled, useUserKey } from '../lounge/enabled'
import { leaveHandover } from '../lounge/roster'
import { useLoungeSession } from '../lounge/session'
import { useLounge } from '../lounge/useLounge'

export function LoungeRoomsSwitch() {
  const user = useUserKey()
  const on = useLoungeEnabled()
  const lounge = useLounge()
  const session = useLoungeSession()
  const [asking, setAsking] = useState(false)
  const room = lounge?.room ?? null
  const heir = room ? leaveHandover(room, lounge!.members, lounge!.memberId).heir : undefined

  const turnOff = (who: string) => {
    // Give up the membership first (a host hands the room to the heir), then close the socket.
    if (lounge?.room) lounge.send({ t: 'leave' })
    if (session.entered) session.exit()
    setLoungeEnabled(who, false)
  }
  const change = (next: boolean) => {
    if (!user) return
    if (next) setLoungeEnabled(user, true)
    else if (room) setAsking(true)
    else turnOff(user)
  }

  return (
    <>
      <Switch label="Lounge Rooms" checked={on} disabled={!user} onChange={change} />
      {asking && room && (
        <ConfirmDialog layer="page" title="Turn off Lounge Rooms?" confirmLabel="Leave and turn off" tone="danger"
          onCancel={() => setAsking(false)} onConfirm={() => { setAsking(false); if (user) turnOff(user) }}>
          You leave the room {room.name}.{heir && <> You are the host. {heir.name} becomes the host when you leave.</>}
        </ConfirmDialog>
      )}
    </>
  )
}
