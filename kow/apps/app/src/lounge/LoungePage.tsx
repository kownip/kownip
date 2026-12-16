// `#/lounge`: Lounge Rooms as a page (the Lounge tab in the bottom bar on a phone, or the button in the top bar). With the
// button, Back returns to where you came from.
// Not in a room: the rooms to join, then Join with code and Create room. In a room: Now Playing, Members, navigation rows
// into dedicated Invite (`#/lounge/invite`) and Room settings (`#/lounge/settings` -> `#/lounge/settings/:section`) pages,
// and Leave or End. The actions stay at the foot of the screen, above the tab bar on a phone.
import type { ReactNode } from 'react'
import { Navigate, useNavigate, useParams } from 'react-router'
import { BackIcon, InviteIcon, MoreGroup, SlidersIcon, slideTo } from '@kow/shared'
import { TopBar } from '../home/page/TopBar'
import { ChromeProvider } from '../home/chrome'
import { tokensChrome } from '../home/TokensChrome'
import { useRawPlay } from '../player/context'
import { usePhoneLayout } from '../phone/PhoneChrome'
import { closeLounge } from '../phone/PhoneLounge'
import { useCurrentLounge } from '../queries/lounges'
import { useJoinNotice } from './LoungeBridge'
import { BrowseActions, Farewell, RoomList } from './views/Browse'
import { RoomExit } from './views/Exit'
import { InviteBody } from './views/Invite'
import { MemberList } from './views/Members'
import { RoomNow } from './views/NowPlaying'
import { QueueBar } from './desk/QueueBar'
import { SettingsFields, editableSettingsTabs } from './views/RoomSettings'
import { findMe, isHostLike } from './roster'
import { useLoungePlace } from './enabled'
import { LoungeDesk } from './desk/LoungeDesk'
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

function SubPage({ title, backTo, children }: { title: string; backTo: string; children: ReactNode }) {
  const navigate = useNavigate()
  const phone = usePhoneLayout()
  const lounge = useLounge()
  const session = useLoungeSession()
  if (!lounge?.room && !session.entered) return <Navigate to="/lounge" replace />
  const back = () => void slideTo(navigate, backTo, 'back')
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm lgp">
        <TopBar onBack={back} />
        <main className="lgp-main">
          <div className="lgp-subhead">
            {!phone && (
              <button type="button" className="icon-btn lgp-back" aria-label="Back" onClick={back}>
                <BackIcon />
              </button>
            )}
            <h1 className="lgp-title">{title}</h1>
          </div>
          {lounge?.room ? children : <p className="lg-note" role="status">Joining…</p>}
        </main>
      </div>
    </ChromeProvider>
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
  const navigate = useNavigate()
  const lounge = useLounge()!
  const room = lounge.room!
  const play = useRawPlay()
  const current = useCurrentLounge()
  const join = useJoinNotice()
  const openPlayer = () => play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
  const go = (to: string) => void slideTo(navigate, to, 'forward')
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
      <QueueBar />
      <Section title="Members">
        <MemberList className="lgp-list" panel />
      </Section>
      <MoreGroup group={{
        label: 'Room options',
        hideLabel: true,
        items: [
          { key: 'invite', label: 'Invite', icon: <InviteIcon />, navigates: true, onSelect: () => go('/lounge/invite') },
          { key: 'settings', label: 'Settings', icon: <SlidersIcon />, navigates: true, onSelect: () => go('/lounge/settings') },
        ],
      }} />
      <div className="lgp-foot"><RoomExit done={() => undefined} form="buttons" /></div>
    </>
  )
}

/** `#/lounge`: the phone's page below, or the wide window's desk (desk/LoungeDesk.tsx). */
export function LoungePage() {
  return usePhoneLayout() ? <PhonePage /> : <LoungeDesk />
}

function PhonePage() {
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

/** `#/lounge/invite`: dedicated Invite & share page, one step in from the room. */
export function LoungeInvitePage() {
  return (
    <SubPage title="Invite" backTo="/lounge">
      <div className="lgp-stack"><InviteBody /></div>
    </SubPage>
  )
}

/** `#/lounge/settings`: Room settings category list, drilling into one page per section. A member who is not the
    host can change only Device: the page shows its settings in place of a list of one. */
export function LoungeSettingsPage() {
  const navigate = useNavigate()
  const lounge = useLounge()
  const like = !!lounge?.room && isHostLike(lounge.room, findMe(lounge.members, lounge.memberId))
  const tabs = editableSettingsTabs(like)
  if (tabs.length === 1) return (
    <SubPage title="Room Settings" backTo="/lounge">
      <div className="lgp-stack"><SettingsFields section={tabs[0]!.id} /></div>
    </SubPage>
  )
  return (
    <SubPage title="Room Settings" backTo="/lounge">
      <MoreGroup group={{
        label: 'Room Settings',
        hideLabel: true,
        items: tabs.map((tab) => ({
          key: tab.id,
          label: tab.label,
          icon: tab.icon,
          navigates: true,
          onSelect: () => void slideTo(navigate, `/lounge/settings/${tab.id}`, 'forward'),
        })),
      }} />
    </SubPage>
  )
}

/** `#/lounge/settings/:section`: one Room settings section (`room`, `playback`, `device`) on its own page. */
export function LoungeSettingsSectionPage() {
  const { section } = useParams()
  const lounge = useLounge()
  const like = !!lounge?.room && isHostLike(lounge.room, findMe(lounge.members, lounge.memberId))
  const tabs = editableSettingsTabs(like)
  const tab = tabs.find((t) => t.id === section)
  if (lounge?.room && !tab) return <Navigate to="/lounge/settings" replace />
  return (
    <SubPage title={tab?.label ?? 'Room Settings'} backTo="/lounge/settings">
      {tab && <div className="lgp-stack"><SettingsFields section={tab.id} /></div>}
    </SubPage>
  )
}
