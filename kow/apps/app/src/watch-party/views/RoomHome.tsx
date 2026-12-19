// The room on a phone, in the Watch Party drawer and on the Watch Party page: the people, what plays, and the queue at the foot.
import { useRawPlay } from '../../player/context'
import { useCurrentWatchPartyRoom } from '../../queries/watchParty'
import { QueueBar } from '../desk/QueueBar'
import { noTitle } from '../roster'
import { RoomClock } from '../RoomClock'
import { useWatchParty } from '../useWatchParty'
import { useJoinNotice } from '../WatchPartyBridge'
import { RoomPeople } from './Members'
import { RoomNow } from './NowPlaying'

/** `place`: the drawer shows the people first, the page shows what plays first. The drawer over the player has no way to open the
    player. `done` runs when the person goes to the player. */
export function RoomHome({ place, onInvite, done }: { place: 'drawer' | 'player' | 'page'; onInvite: () => void; done?: () => void }) {
  const room = useWatchParty()!.room!
  const play = useRawPlay()
  const current = useCurrentWatchPartyRoom()
  const join = useJoinNotice()
  const empty = noTitle(room)
  const open = () => { play({ id: String(room.item_id), title: current.data?.item?.title ?? '' }); done?.() }
  const now = (
    <div className="wp-home-now" data-empty={empty || undefined}>
      <RoomNow onOpen={empty || place === 'player' || join.notice ? undefined : open} />
      {!empty && join.notice && <button type="button" className="btn primary wp-home-join" onClick={() => { join.join(); done?.() }}>Join</button>}
    </div>
  )
  return (
    <div className="wp-home" data-place={place}>
      {place === 'page' && now}
      <RoomPeople onInvite={onInvite} />
      {place !== 'page' && now}
      <RoomClock place="menu" />
      <QueueBar />
    </div>
  )
}
