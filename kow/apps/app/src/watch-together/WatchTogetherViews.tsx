// The Watch Together widget's panel and the room view. The other views (rooms to join, members, settings, invite) are in views/.
import { useCallback, useState } from 'react'
import { InviteIcon, SlidersIcon, usePhone } from '@kow/shared'
import { useOpenItem, useRawPlay } from '../player/context'
import { useCurrentWatchTogetherRoom } from '../queries/watchTogether'
import { noTitle, sameId } from './roster'
import { useWatchTogetherSession } from './session'
import { useWatchTogether } from './useWatchTogether'
import { RoomClock } from './RoomClock'
import { SettingsView } from './views/RoomSettings'
import { InviteView } from './views/Invite'
import { Joining, useSheetHead } from './views/sheetHead'
import { Browse } from './views/Browse'
import { ExitConfirm, RoomExit, useExit } from './views/Exit'
import { IconAct, NowPlaying } from './views/NowPlaying'
import { MemberList } from './views/Members'
import { QueueBar } from './desk/QueueBar'
import { Launcher } from './views/Launcher'

type View = 'main' | 'settings' | 'invite'

export function WatchTogetherPanel({ onClose, variant }: { onClose: () => void; variant: 'header' | 'player' }) {
  const watchTogether = useWatchTogether()
  const session = useWatchTogetherSession()
  const phone = usePhone()
  const [view, setView] = useState<View>('main')
  // The header menu on a wide window is the launcher; the phone sheet and the player's menu keep the full views.
  if (variant === 'header' && !phone) return <Launcher onClose={onClose} />
  if (watchTogether?.room) {
    if (view === 'settings') return <SettingsView onBack={() => setView('main')} />
    if (view === 'invite') return <InviteView onBack={() => setView('main')} />
    return <RoomView onView={setView} onClose={onClose} variant={variant} />
  }
  if (session.entered) return <Joining />
  return <Browse />
}

function RoomView({ onView, onClose, variant }: { onView: (v: View) => void; onClose: () => void; variant: 'header' | 'player' }) {
  const watchTogether = useWatchTogether()!
  const play = useRawPlay()
  const openItem = useOpenItem()
  const current = useCurrentWatchTogetherRoom()
  const room = watchTogether.room!
  const watchingRoomItem = variant === 'player' && !noTitle(room) && sameId(room.item_id, openItem)
  const openPlayer = () => {
    play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
    onClose()
  }
  const openSettings = useCallback(() => onView('settings'), [onView])
  // In the phone drawer the room's name and Settings go in the drawer's header.
  // Every member opens Settings: the device's own settings are there (the room's are read-only for a guest).
  const inSheet = useSheetHead({ title: room.name, settings: openSettings })
  // Leave asks in the bottom row (with Cancel, Leave, and End room for the host). `back` marks returning focus after Cancel.
  const exit = useExit(onClose)
  const [asking, setAsking] = useState(false)
  const [back, setBack] = useState(false)
  const empty = noTitle(room)
  const showNow = !empty && !watchingRoomItem

  return (
    <section className="wt-view" aria-label={room.name}>
      {showNow ? (
        <NowPlaying onOpen={variant === 'header' ? openPlayer : undefined} />
      ) : !inSheet ? (
        <div className="wt-room-header">
          <h2 className="wt-room-name">{room.name}</h2>
          {empty && watchTogether.stoppedBy && <span className="wt-note-small" role="status">{watchTogether.stoppedBy} stopped the video</span>}
        </div>
      ) : empty && watchTogether.stoppedBy ? (
        <p className="wt-note" role="status">{watchTogether.stoppedBy} stopped the video</p>
      ) : null}
      <RoomClock place="menu" />
      <QueueBar />
      <MemberList />
      {asking ? (
        <ExitConfirm imHost={exit.imHost} heir={exit.heir?.name} onCancel={() => { setBack(true); setAsking(false) }} onLeave={exit.leave} onEnd={exit.end} />
      ) : (
        <div className="wt-bar" data-back={back || undefined}>
          <span className="wt-bar-side">
            <IconAct label="Invite" onClick={() => onView('invite')}><InviteIcon /></IconAct>
          </span>
          {!inSheet && <button type="button" className="btn wt-bar-settings" onClick={openSettings}><SlidersIcon />Settings</button>}
          <span className="wt-bar-side wt-bar-end">
            <RoomExit done={onClose} form="icons" onAsk={() => { setBack(false); setAsking(true) }} focus={back} />
          </span>
        </div>
      )}
    </section>
  )
}
