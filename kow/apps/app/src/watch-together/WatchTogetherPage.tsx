// `#/watch-together`: Watch Together as a page (the Rooms tab in the bottom bar on a phone, or the button in the top bar). With the
// button, Back returns to where you came from.
// Not in a room: the rooms to join, then Join with code and Create room. In a room: Now Playing, Members, navigation rows
// into dedicated Invite (`#/watch-together/invite`) and Room settings (`#/watch-together/settings` -> `#/watch-together/settings/:section`) pages,
// and Leave or End. The actions stay at the foot of the screen, above the tab bar on a phone.
import type { ReactNode } from 'react'
import { Navigate, useNavigate, useParams } from 'react-router'
import { BackIcon, InviteIcon, MoreGroup, SlidersIcon, slideTo } from '@kow/shared'
import { TopBar } from '../home/page/TopBar'
import { ChromeProvider } from '../home/chrome'
import { tokensChrome } from '../home/TokensChrome'
import { useRawPlay } from '../player/context'
import { usePhoneLayout } from '../phone/PhoneChrome'
import { closeWatchTogether } from '../phone/PhoneWatchTogether'
import { useCurrentWatchTogetherRoom } from '../queries/watchTogether'
import { useJoinNotice } from './WatchTogetherBridge'
import { BrowseActions, Farewell, RoomList } from './views/Browse'
import { RoomExit } from './views/Exit'
import { InviteBody } from './views/Invite'
import { MemberList } from './views/Members'
import { RoomNow } from './views/NowPlaying'
import { QueueBar } from './desk/QueueBar'
import { SettingsFields, editableSettingsTabs } from './views/RoomSettings'
import { findMe, isHostLike } from './roster'
import { useWatchTogetherPlace } from './enabled'
import { WatchTogetherDesk } from './desk/WatchTogetherDesk'
import { useWatchTogetherSession } from './session'
import { useWatchTogether } from './useWatchTogether'
import './WatchTogetherWidget.css'
import './WatchTogetherPage.css'

function Section({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <section className="wtp-section" aria-label={title}>
      {title && <h2 className="wtp-head">{title}</h2>}
      {children}
    </section>
  )
}

function SubPage({ title, backTo, children }: { title: string; backTo: string; children: ReactNode }) {
  const navigate = useNavigate()
  const phone = usePhoneLayout()
  const watchTogether = useWatchTogether()
  const session = useWatchTogetherSession()
  if (!watchTogether?.room && !session.entered) return <Navigate to="/watch-together" replace />
  const back = () => void slideTo(navigate, backTo, 'back')
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm lgp">
        <TopBar onBack={back} />
        <main className="wtp-main">
          <div className="wtp-subhead">
            {!phone && (
              <button type="button" className="icon-btn wtp-back" aria-label="Back" onClick={back}>
                <BackIcon />
              </button>
            )}
            <h1 className="wtp-title">{title}</h1>
          </div>
          {watchTogether?.room ? children : <p className="wt-note" role="status">Joining…</p>}
        </main>
      </div>
    </ChromeProvider>
  )
}

function OutOfRoom() {
  const session = useWatchTogetherSession()
  return (
    <>
      <Farewell />
      {session.entered && <p className="wt-note" role="status">Joining…</p>}
      <Section title="Rooms to join"><RoomList /></Section>
      <div className="wtp-foot"><BrowseActions /></div>
    </>
  )
}

function InRoom() {
  const navigate = useNavigate()
  const watchTogether = useWatchTogether()!
  const room = watchTogether.room!
  const play = useRawPlay()
  const current = useCurrentWatchTogetherRoom()
  const join = useJoinNotice()
  const openPlayer = () => play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
  const go = (to: string) => void slideTo(navigate, to, 'forward')
  return (
    <>
      <Section title="Now playing">
        <div className="wtp-now">
          <RoomNow onOpen={room.item_id !== null && !join.notice ? openPlayer : undefined} />
          {room.item_id !== null && (join.notice
            ? <button type="button" className="btn primary wtp-wide" onClick={join.join}>Join</button>
            : <button type="button" className="btn primary wtp-wide" onClick={openPlayer}>Open player</button>)}
        </div>
      </Section>
      <QueueBar />
      <Section title="Members">
        <MemberList className="wtp-list" panel />
      </Section>
      <MoreGroup group={{
        label: 'Room options',
        hideLabel: true,
        items: [
          { key: 'invite', label: 'Invite', icon: <InviteIcon />, navigates: true, onSelect: () => go('/watch-together/invite') },
          { key: 'settings', label: 'Settings', icon: <SlidersIcon />, navigates: true, onSelect: () => go('/watch-together/settings') },
        ],
      }} />
      <div className="wtp-foot"><RoomExit done={() => undefined} form="buttons" /></div>
    </>
  )
}

/** `#/watch-together`: the phone's page below, or the wide window's desk (desk/WatchTogetherDesk.tsx). */
export function WatchTogetherPage() {
  return usePhoneLayout() ? <PhonePage /> : <WatchTogetherDesk />
}

function PhonePage() {
  const navigate = useNavigate()
  const watchTogether = useWatchTogether()
  const place = useWatchTogetherPlace()
  const inRoom = !!watchTogether?.room
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm lgp">
        <TopBar onBack={place === 'top' ? () => closeWatchTogether(navigate) : undefined} />
        <main className="wtp-main">
          <h1 className="wtp-title">{inRoom ? watchTogether.room!.name : 'Watch Together'}</h1>
          {inRoom ? <InRoom /> : <OutOfRoom />}
        </main>
      </div>
    </ChromeProvider>
  )
}

/** `#/watch-together/invite`: dedicated Invite & share page, one step in from the room. */
export function WatchTogetherInvitePage() {
  return (
    <SubPage title="Invite" backTo="/watch-together">
      <div className="wtp-stack"><InviteBody /></div>
    </SubPage>
  )
}

/** `#/watch-together/settings`: Room settings category list, drilling into one page per section. A member who is not the
    host can change only Device: the page shows its settings in place of a list of one. */
export function WatchTogetherSettingsPage() {
  const navigate = useNavigate()
  const watchTogether = useWatchTogether()
  const like = !!watchTogether?.room && isHostLike(watchTogether.room, findMe(watchTogether.members, watchTogether.memberId))
  const tabs = editableSettingsTabs(like)
  if (tabs.length === 1) return (
    <SubPage title="Room Settings" backTo="/watch-together">
      <div className="wtp-stack"><SettingsFields section={tabs[0]!.id} /></div>
    </SubPage>
  )
  return (
    <SubPage title="Room Settings" backTo="/watch-together">
      <MoreGroup group={{
        label: 'Room Settings',
        hideLabel: true,
        items: tabs.map((tab) => ({
          key: tab.id,
          label: tab.label,
          icon: tab.icon,
          navigates: true,
          onSelect: () => void slideTo(navigate, `/watch-together/settings/${tab.id}`, 'forward'),
        })),
      }} />
    </SubPage>
  )
}

/** `#/watch-together/settings/:section`: one Room settings section (`room`, `playback`, `device`) on its own page. */
export function WatchTogetherSettingsSectionPage() {
  const { section } = useParams()
  const watchTogether = useWatchTogether()
  const like = !!watchTogether?.room && isHostLike(watchTogether.room, findMe(watchTogether.members, watchTogether.memberId))
  const tabs = editableSettingsTabs(like)
  const tab = tabs.find((t) => t.id === section)
  if (watchTogether?.room && !tab) return <Navigate to="/watch-together/settings" replace />
  return (
    <SubPage title={tab?.label ?? 'Room Settings'} backTo="/watch-together/settings">
      {tab && <div className="wtp-stack"><SettingsFields section={tab.id} /></div>}
    </SubPage>
  )
}
