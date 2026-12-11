// The Lounge widget's panel and the room view. The other views (rooms to join, members, settings, invite) are in views/.
import { useCallback, useState } from 'react'
import { InviteIcon, SlidersIcon } from '@kow/shared'
import { useOpenItem, useRawPlay } from '../player/context'
import { useCurrentLounge } from '../queries/lounges'
import { noTitle, sameId } from './roster'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'
import { RoomClock } from './RoomClock'
import { SettingsView } from './views/RoomSettings'
import { InviteView } from './views/Invite'
import { Joining, useSheetHead } from './views/sheetHead'
import { Browse } from './views/Browse'
import { type ExitAsk, ExitConfirm, RoomExit, useExit } from './views/Exit'
import { IconAct, RoomNow } from './views/NowPlaying'
import { MemberList } from './views/Members'

type View = 'main' | 'settings' | 'invite'

export function LoungePanel({ onClose, variant }: { onClose: () => void; variant: 'header' | 'player' }) {
  const lounge = useLounge()
  const session = useLoungeSession()
  const [view, setView] = useState<View>('main')
  if (lounge?.room) {
    if (view === 'settings') return <SettingsView onBack={() => setView('main')} />
    if (view === 'invite') return <InviteView onBack={() => setView('main')} />
    return <RoomView onView={setView} onClose={onClose} variant={variant} />
  }
  if (session.entered) return <Joining />
  return <Browse />
}

function RoomView({ onView, onClose, variant }: { onView: (v: View) => void; onClose: () => void; variant: 'header' | 'player' }) {
  const lounge = useLounge()!
  const play = useRawPlay()
  const openItem = useOpenItem()
  const current = useCurrentLounge()
  const room = lounge.room!
  const watchingRoomItem = variant === 'player' && !noTitle(room) && sameId(room.item_id, openItem)
  const openPlayer = () => {
    play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
    onClose()
  }
  const openSettings = useCallback(() => onView('settings'), [onView])
  // In the phone drawer the room's name and Settings go in the drawer's header.
  // Every member opens Settings: the device's own settings are there (the room's are read-only for a guest).
  const inSheet = useSheetHead({ title: room.name, settings: openSettings })
  // End and Leave ask in the bottom row. `back` marks the row that comes back after Cancel.
  const exit = useExit(onClose)
  const [ask, setAsk] = useState<ExitAsk | null>(null)
  const [back, setBack] = useState<ExitAsk>()

  return (
    <section className="lg-view" aria-label={room.name}>
      {!watchingRoomItem && <RoomNow onOpen={variant === 'header' ? openPlayer : undefined} />}
      <RoomClock place="menu" />
      <MemberList />
      {ask ? (
        <ExitConfirm ask={ask} heir={exit.heir?.name} onCancel={() => { setBack(ask); setAsk(null) }} onConfirm={ask === 'end' ? exit.end : exit.leave} />
      ) : (
        <div className="lg-bar" data-back={back}>
          <span className="lg-bar-side">
            <IconAct label="Invite" onClick={() => onView('invite')}><InviteIcon /></IconAct>
          </span>
          {!inSheet && <button type="button" className="btn lg-bar-settings" onClick={openSettings}><SlidersIcon />Settings</button>}
          <span className="lg-bar-side lg-bar-end">
            <RoomExit done={onClose} form="icons" onAsk={setAsk} focus={back} />
          </span>
        </div>
      )}
    </section>
  )
}
