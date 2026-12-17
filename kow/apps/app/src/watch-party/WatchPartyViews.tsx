// The Watch Party widget's panel and the room view. The other views (rooms to join, members, settings, invite) are in views/.
import { useCallback, useState } from 'react'
import { InviteIcon, SlidersIcon, usePhone } from '@kow/shared'
import { useOpenItem, useRawPlay } from '../player/context'
import { useCurrentWatchPartyRoom } from '../queries/watchParty'
import { noTitle, sameId } from './roster'
import { useWatchPartySession } from './session'
import { useWatchParty } from './useWatchParty'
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

export function WatchPartyPanel({ onClose, variant }: { onClose: () => void; variant: 'header' | 'player' }) {
  const watchParty = useWatchParty()
  const session = useWatchPartySession()
  const phone = usePhone()
  const [view, setView] = useState<View>('main')
  // The header menu on a wide window is the launcher; the phone sheet and the player's menu keep the full views.
  if (variant === 'header' && !phone) return <Launcher onClose={onClose} />
  if (watchParty?.room) {
    if (view === 'settings') return <SettingsView onBack={() => setView('main')} />
    if (view === 'invite') return <InviteView onBack={() => setView('main')} />
    return <RoomView onView={setView} onClose={onClose} variant={variant} />
  }
  if (session.entered) return <Joining />
  return <Browse />
}

function RoomView({ onView, onClose, variant }: { onView: (v: View) => void; onClose: () => void; variant: 'header' | 'player' }) {
  const watchParty = useWatchParty()!
  const play = useRawPlay()
  const openItem = useOpenItem()
  const current = useCurrentWatchPartyRoom()
  const room = watchParty.room!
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
    <section className="wp-view" aria-label={room.name}>
      {showNow ? (
        <NowPlaying onOpen={variant === 'header' ? openPlayer : undefined} />
      ) : !inSheet ? (
        <div className="wp-room-header">
          <h2 className="wp-room-name">{room.name}</h2>
          {empty && watchParty.stoppedBy && <span className="wp-note-small" role="status">{watchParty.stoppedBy} stopped the video</span>}
        </div>
      ) : empty && watchParty.stoppedBy ? (
        <p className="wp-note" role="status">{watchParty.stoppedBy} stopped the video</p>
      ) : null}
      <RoomClock place="menu" />
      <QueueBar />
      <MemberList />
      {asking ? (
        <ExitConfirm imHost={exit.imHost} heir={exit.heir?.name} onCancel={() => { setBack(true); setAsking(false) }} onLeave={exit.leave} onEnd={exit.end} />
      ) : (
        <div className="wp-bar" data-back={back || undefined}>
          <span className="wp-bar-side">
            <IconAct label="Invite" onClick={() => onView('invite')}><InviteIcon /></IconAct>
          </span>
          {!inSheet && <button type="button" className="btn wp-bar-settings" onClick={openSettings}><SlidersIcon />Settings</button>}
          <span className="wp-bar-side wp-bar-end">
            <RoomExit done={onClose} form="icons" onAsk={() => { setBack(false); setAsking(true) }} focus={back} />
          </span>
        </div>
      )}
    </section>
  )
}
