// The Lounge Rooms card at the top of the phone's More page: a glance at watching together. In a room it shows the room,
// what it plays and who is in it; out of one, how many rooms are open. The whole card opens `#/lounge`.
import type { ReactNode } from 'react'
import { Avatar, ChevronIcon, Surface } from '@kow/shared'
import { useLoungeList } from '../lounge/api'
import { useLoungeEnabled } from '../lounge/enabled'
import { Still, useRoomTitle } from '../lounge/roomTitle'
import { sameId, shortTitle } from '../lounge/roster'
import { useLoungeSession } from '../lounge/session'
import { useLounge } from '../lounge/useLounge'
import '../lounge/LoungeWidget.css'

/** Up to four people, as overlapping avatars (the Lounge panel's faces). */
function Faces({ names }: { names: string[] }) {
  if (!names.length) return null
  return (
    <span className="lg-faces mo-lg-faces" aria-hidden="true">
      {names.slice(0, 4).map((name, i) => <span key={`${i}-${name}`} className="lg-face"><Avatar name={name} /></span>)}
    </span>
  )
}

/** Nothing while this user has Lounge Rooms off (enabled.ts). */
export function MoreLounge({ onOpen }: { onOpen: () => void }) {
  return useLoungeEnabled() ? <LoungeCard onOpen={onOpen} /> : null
}

function LoungeCard({ onOpen }: { onOpen: () => void }) {
  const lounge = useLounge()
  const session = useLoungeSession()
  const room = lounge?.room ?? null
  const title = useRoomTitle()
  const list = useLoungeList(!room)

  if (room) {
    // One face per person, not per device.
    const people = [...new Map((lounge?.members ?? []).map((m) => [String(m.user_id), m.name])).values()]
    const playing = room.item_id === null ? 'No title yet' : title.parts ? shortTitle(title.parts) : 'Loading…'
    return (
      <Card onOpen={onOpen} label={`Lounge Room ${room.name}, ${people.length} ${people.length === 1 ? 'person' : 'people'}`} live
        art={<Still key={String(room.item_id)} srcs={room.item_id === null ? undefined : title.info?.posters} className="mo-lg-art" />}
        eyebrow="In a Lounge Room" name={room.name} line={playing}
        foot={<><Faces names={people} /><span>{people.length === 1 ? 'Just you' : `${people.length} watching together`}</span></>} />
    )
  }

  const rooms = (list.data ?? []).filter((e) => !session.entered || !sameId(e.id, session.entered.id))
  const hosts = rooms.map((e) => e.host.name)
  const count = rooms.length
  const foot = session.entered ? <span>Joining…</span>
    : list.isPending ? <span className="mo-lg-quiet">Looking for rooms…</span>
    : count ? <><Faces names={hosts} /><span>{count === 1 ? '1 room open' : `${count} rooms open`}</span></>
    : <span className="mo-lg-quiet">No rooms open. Start one, or join with a code.</span>
  return (
    <Card onOpen={onOpen} label={`Lounge Rooms${count ? `, ${count} open` : ''}`}
      art={<Still srcs={undefined} className="mo-lg-art" />}
      eyebrow="Watch together" name="Lounge Rooms" line="Watch in sync with friends" foot={foot} />
  )
}

function Card({ onOpen, label, art, eyebrow, name, line, foot, live = false }: { onOpen: () => void; label: string; art: ReactNode; eyebrow: string; name: string; line: string; foot: ReactNode; live?: boolean }) {
  return (
    <Surface as="section" variant="panel" className="mo-lg" aria-label="Lounge Rooms" data-live={live || undefined}>
      <button type="button" className="mo-lg-btn" aria-label={label} onClick={onOpen}>
        <span className="mo-lg-top">
          {art}
          <span className="mo-lg-text">
            <span className="mo-lg-eyebrow">{live && <span className="mo-lg-dot" aria-hidden="true" />}{eyebrow}</span>
            <b>{name}</b>
            <span className="mo-lg-line">{line}</span>
          </span>
          <ChevronIcon className="mo-lg-chevron" />
        </span>
        <span className="mo-lg-foot">{foot}</span>
      </button>
    </Surface>
  )
}
