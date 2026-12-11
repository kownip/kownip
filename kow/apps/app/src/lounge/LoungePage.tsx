// `#/lounge`: Lounge Rooms as a page (the Lounge tab in the bottom bar on a phone, or the button in the top bar). With the
// button, Back returns to where you came from.
// Not in a room: the rooms to join, then Join with code and Create room. In a room: Now Playing, Members, Invite, Settings (host and acting host) and Leave or End.
// The actions (Join with code and Create room, or Leave and End) stay at the foot of the screen, above the tab bar on a phone.
import type { ReactNode } from 'react'
import { useNavigate } from 'react-router'
import { TopBar } from '../home/page/TopBar'
import { ChromeProvider } from '../home/chrome'
import { tokensChrome } from '../home/TokensChrome'
import { useRawPlay } from '../player/context'
import { closeLounge } from '../phone/PhoneLounge'
import { useCurrentLounge } from '../queries/lounges'
import { useJoinNotice } from './LoungeBridge'
import { BrowseActions, Farewell, RoomList } from './views/Browse'
import { RoomExit } from './views/Exit'
import { InviteBody } from './views/Invite'
import { MemberList } from './views/Members'
import { RoomNow } from './views/NowPlaying'
import { SettingsFields } from './views/RoomSettings'
import { useLoungePlace } from './enabled'
import { useLoungeSession } from './session'
import { useLounge } from './useLounge'
import './LoungeWidget.css'
import './LoungePage.css'

function Section({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <section className="lgp-section" aria-label={title}>
      {title && <h2 className="lgp-head">{title}</h2>}
      {children}
    </section>
  )
}

function OutOfRoom() {
  const session = useLoungeSession()
  return (
    <>
      <Farewell />
      {session.entered && <p className="lg-note" role="status">Joining…</p>}
      <Section title="Rooms to join"><RoomList /></Section>
      <div className="lgp-foot"><BrowseActions /></div>
    </>
  )
}

function InRoom() {
  const lounge = useLounge()!
  const room = lounge.room!
  const play = useRawPlay()
  const current = useCurrentLounge()
  const join = useJoinNotice()
  const openPlayer = () => play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
  return (
    <>
      <Section title="Now playing">
        <div className="lgp-now">
          <RoomNow onOpen={room.item_id !== null && !join.notice ? openPlayer : undefined} />
          {room.item_id !== null && (join.notice
            ? <button type="button" className="btn primary lgp-wide" onClick={join.join}>Join</button>
            : <button type="button" className="btn primary lgp-wide" onClick={openPlayer}>Open player</button>)}
        </div>
      </Section>
      <Section title="Members">
        <MemberList className="lgp-list" panel />
      </Section>
      <Section title="Invite"><div className="lgp-stack"><InviteBody /></div></Section>
      <Section title="Settings"><div className="lgp-stack"><SettingsFields /></div></Section>
      <div className="lgp-foot"><RoomExit done={() => undefined} form="buttons" /></div>
    </>
  )
}

export function LoungePage() {
  const navigate = useNavigate()
  const lounge = useLounge()
  const place = useLoungePlace()
  const inRoom = !!lounge?.room
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm lgp">
        <TopBar onBack={place === 'top' ? () => closeLounge(navigate) : undefined} />
        <main className="lgp-main">
          <h1 className="lgp-title">{inRoom ? lounge.room!.name : 'Lounge Rooms'}</h1>
          {inRoom ? <InRoom /> : <OutOfRoom />}
        </main>
      </div>
    </ChromeProvider>
  )
}
