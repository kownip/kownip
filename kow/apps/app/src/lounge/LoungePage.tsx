// `#/lounge`: Lounge Rooms as a page (More → Lounge Rooms on a phone). Not in a room: a code, Start, and the rooms to
// join. In a room: Now Playing, Members, Invite, Settings (host and acting host) and Leave or End.
import type { ReactNode } from 'react'
import { useNavigate } from 'react-router'
import { slideTo } from '@kow/shared'
import { TopBar } from '../home/HomePage'
import { ChromeProvider } from '../home/chrome'
import { tokensChrome } from '../home/TokensChrome'
import { useRawPlay } from '../player/context'
import { useCurrentLounge } from './api'
import { useJoinNotice } from './LoungeBridge'
import { Farewell, InviteBody, JoinWithCode, RoomExit, RoomList, RoomNow, SettingsFields, StartRoom, MemberList } from './LoungeViews'
import { findMe, isHostLike } from './roster'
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
      <Section title="Join with a code"><JoinWithCode /></Section>
      <Section><StartRoom /></Section>
      <Section title="Rooms to join"><RoomList /></Section>
    </>
  )
}

function InRoom() {
  const lounge = useLounge()!
  const room = lounge.room!
  const play = useRawPlay()
  const current = useCurrentLounge()
  const join = useJoinNotice()
  const like = isHostLike(room, findMe(lounge.members, lounge.memberId))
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
      {like && <Section title="Settings"><div className="lgp-stack"><SettingsFields /></div></Section>}
      <Section><RoomExit done={() => undefined} form="buttons" /></Section>
    </>
  )
}

export function LoungePage() {
  const navigate = useNavigate()
  const lounge = useLounge()
  const inRoom = !!lounge?.room
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm lgp">
        <TopBar onBack={() => (window.history.length > 1 ? navigate(-1) : void slideTo(navigate, '/more', 'fade'))} />
        <main className="lgp-main">
          <h1 className="lgp-title">{inRoom ? lounge.room!.name : 'Lounge Rooms'}</h1>
          {inRoom ? <InRoom /> : <OutOfRoom />}
        </main>
      </div>
    </ChromeProvider>
  )
}
