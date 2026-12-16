// The header menu on a wide window: information, and the way to the Watch Together page. It does no room work itself: Create room,
// Join, Invite, Leave and the room's settings are all on the page (`#/watch-together`). Not in a room: the rooms that are open.
// In a room: who is here (top right), the host, what plays (its poster opens the player) and who needs attention. Both end in one button to the page.
// The phone sheet and the player's menu keep the full views (Browse, the room view).
import { useNavigate } from 'react-router'
import { Avatar, ChevronIcon, PlayIcon } from '@kow/shared'
import { useWatchTogetherList, useRoomItem, type WatchTogetherListEntry } from '../../queries/watchTogether'
import { useRawPlay } from '../../player/context'
import { stamp } from '../../player/time'
import { Still, useRoomTitle } from '../roomTitle'
import { findMe, hostOf, isHost, joinNames, markOf, MARK_LABEL, needsAttention, noTitle, onePerUser, positionNow, sameId, shortTitle, titleParts } from '../roster'
import { useWatchTogetherSession } from '../session'
import { useWatchTogether } from '../useWatchTogether'
import { Farewell } from './Browse'
import { Head, Joining } from './sheetHead'
import { useServerNow } from './NowPlaying'

const SHOWN = 3

/** One open room, to read: its title's still, its name, what plays and how many are in it. */
function Row({ e }: { e: WatchTogetherListEntry }) {
  const art = useRoomItem(e.item?.id ?? null, e.item?.kind, null).data
  const title = e.item ? shortTitle(titleParts(e.item.title)) : 'No title yet'
  return (
    <li className="wt-launch-row">
      <Still srcs={art?.stills} className="wt-launch-thumb" />
      <span className="wt-main"><b>{e.name}</b><span>{title} · {e.member_count} {e.member_count === 1 ? 'member' : 'members'}</span></span>
    </li>
  )
}

/** The one action of the menu: the Watch Together page. */
function OpenPage({ label, onClose }: { label: string; onClose: () => void }) {
  const navigate = useNavigate()
  return <button type="button" className="btn primary wt-launch-open" onClick={() => { void navigate('/watch-together'); onClose() }}>{label}<ChevronIcon /></button>
}

function Away({ onClose }: { onClose: () => void }) {
  const session = useWatchTogetherSession()
  const list = useWatchTogetherList()
  const rooms = (list.data ?? []).filter((e) => !session.entered || !sameId(e.id, session.entered.id))
  return (
    <section className="wt-view wt-launch" aria-label="Watch Together">
      <Head title="Watch Together" />
      <Farewell />
      <h3 className="wt-launch-label">{rooms.length ? `Open now · ${rooms.length}` : 'Open now'}</h3>
      {rooms.length > 0 && (
        <ul className="wt-launch-list" aria-label="Open rooms">
          {rooms.slice(0, SHOWN).map((e) => <Row key={e.id} e={e} />)}
          {rooms.length > SHOWN && <li className="wt-launch-rest">and {rooms.length - SHOWN} more</li>}
        </ul>
      )}
      {list.isSuccess && rooms.length === 0 && <p className="wt-launch-empty">No open rooms right now.</p>}
      {list.isError && <p className="wt-note" role="alert">Could not load the rooms.</p>}
      <OpenPage label="Open Watch Together" onClose={onClose} />
    </section>
  )
}

function InRoom({ onClose }: { onClose: () => void }) {
  const watchTogether = useWatchTogether()!
  const room = watchTogether.room!
  const title = useRoomTitle()
  const play = useRawPlay()
  const now = useServerNow()
  const me = findMe(watchTogether.members, watchTogether.memberId)
  const host = hostOf(room, watchTogether.members)
  const people = onePerUser(watchTogether.members, watchTogether.memberId)
  const needy = people.filter((m) => !sameId(m.id, watchTogether.memberId) && (needsAttention(markOf(m, room)) || markOf(m, room) === 'joining'))
  const length = title.info?.durationMs ? title.info.durationMs / 1000 : 0
  const at = Math.min(positionNow(room, now), length || Infinity)
  const playing = room.phase === 'playing'
  const empty = noTitle(room)
  // "Jo is catching up", "Jo can't play": the first one's mark names the group. "Can't play" takes no "is".
  const names = joinNames(needy.map((m) => m.name))
  const mark = needy.length ? markOf(needy[0]!, room) : undefined
  const who = !mark ? undefined
    : mark === 'cant_play' ? `${names} can't play`
    : `${names} ${needy.length === 1 ? 'is' : 'are'} ${MARK_LABEL[mark].toLowerCase()}`
  const role = me && isHost(room, me) ? 'You are the host' : host ? `${host.name} is the host` : undefined
  return (
    <section className="wt-view wt-launch" aria-label={room.name}>
      <Head title={room.name}>
        <span className="wt-avs wt-launch-avs" role="img" aria-label={`${people.length} in the room`}>
          {people.slice(0, 4).map((m) => <span key={String(m.user_id)} className="wt-av" data-ring={needsAttention(markOf(m, room)) || undefined}><Avatar name={m.name} /></span>)}
          {people.length > 4 && <span className="wt-more">+{people.length - 4}</span>}
        </span>
      </Head>
      {role && <p className="wt-launch-lede">{role}</p>}
      <div className="wt-launch-now" data-material="well" data-empty={empty || undefined}>
        <Still srcs={title.info?.stills} className="wt-launch-still" />
        <div className="wt-launch-cap">
          <span className="wt-launch-what">
            <b>{empty ? 'No title yet' : title.parts ? shortTitle(title.parts) : room.name}</b>
            <span>{empty ? 'Play any title to watch it in the room.' : `${playing ? 'Playing' : 'Paused'} · ${stamp(at)}${length ? ` / ${stamp(length)}` : ''}`}</span>
          </span>
        </div>
        {!empty && <span className="wt-progress wt-launch-bar" aria-hidden="true"><i style={{ width: `${length ? (at / length) * 100 : 0}%` }} /></span>}
        {/* The poster opens the room's title in the player page; Play shows on hover. Exiting the player returns to the room. */}
        {!empty && (
          <button type="button" className="wt-launch-play" aria-label={`Play ${title.parts ? shortTitle(title.parts) : 'the room\'s title'}`}
            onClick={() => { play({ id: String(room.item_id), title: title.ref?.title ?? '', page: true }); onClose() }}>
            <span aria-hidden="true"><PlayIcon /></span>
          </button>
        )}
      </div>
      {who && <p className="wt-launch-warn" data-tone={mark === 'joining' ? undefined : 'warn'}>{who}</p>}
      <OpenPage label="Open room" onClose={onClose} />
    </section>
  )
}

/** The header menu's content on a wide window. */
export function Launcher({ onClose }: { onClose: () => void }) {
  const watchTogether = useWatchTogether()
  const session = useWatchTogetherSession()
  if (watchTogether?.room) return <InRoom onClose={onClose} />
  if (session.entered) return <Joining />
  return <Away onClose={onClose} />
}
