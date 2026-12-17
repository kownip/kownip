// `#/watch-party`: Watch Party as a page (the Watch Party tab in the bottom bar on a phone, or the button in the top bar). With the
// button, Back returns to where you came from.
// Not in a room: the rooms to join, then Join with code and Create room. In a room: Now Playing, Members, navigation rows
// into dedicated Invite (`#/watch-party/invite`) and Room settings (`#/watch-party/settings` -> `#/watch-party/settings/:section`) pages,
// and Leave or End. The actions stay at the foot of the screen, above the tab bar on a phone.
import type { ReactNode } from 'react'
import { Navigate, useNavigate, useParams } from 'react-router'
import { BackIcon, InviteIcon, MoreGroup, SlidersIcon, slideTo } from '@kow/shared'
import { TopBar } from '../home/page/TopBar'
import { ChromeProvider } from '../home/chrome'
import { tokensChrome } from '../home/TokensChrome'
import { useRawPlay } from '../player/context'
import { usePhoneLayout } from '../phone/PhoneChrome'
import { closeWatchParty } from '../phone/PhoneWatchParty'
import { useCurrentWatchPartyRoom } from '../queries/watchParty'
import { useJoinNotice } from './WatchPartyBridge'
import { BrowseActions, Farewell, RoomList } from './views/Browse'
import { RoomExit } from './views/Exit'
import { InviteBody } from './views/Invite'
import { MemberList } from './views/Members'
import { RoomNow } from './views/NowPlaying'
import { QueueBar } from './desk/QueueBar'
import { SettingsFields, editableSettingsTabs } from './views/RoomSettings'
import { findMe, isHostLike } from './roster'
import { useWatchPartyPlace } from './enabled'
import { WatchPartyDesk } from './desk/WatchPartyDesk'
import { useWatchPartySession } from './session'
import { useWatchParty } from './useWatchParty'
import './WatchPartyWidget.css'
import './WatchPartyPage.css'

function Section({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <section className="wpp-section" aria-label={title}>
      {title && <h2 className="wpp-head">{title}</h2>}
      {children}
    </section>
  )
}

function SubPage({ title, backTo, children }: { title: string; backTo: string; children: ReactNode }) {
  const navigate = useNavigate()
  const phone = usePhoneLayout()
  const watchParty = useWatchParty()
  const session = useWatchPartySession()
  if (!watchParty?.room && !session.entered) return <Navigate to="/watch-party" replace />
  const back = () => void slideTo(navigate, backTo, 'back')
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm lgp">
        <TopBar onBack={back} />
        <main className="wpp-main">
          <div className="wpp-subhead">
            {!phone && (
              <button type="button" className="icon-btn wpp-back" aria-label="Back" onClick={back}>
                <BackIcon />
              </button>
            )}
            <h1 className="wpp-title">{title}</h1>
          </div>
          {watchParty?.room ? children : <p className="wp-note" role="status">Joining…</p>}
        </main>
      </div>
    </ChromeProvider>
  )
}

function OutOfRoom() {
  const session = useWatchPartySession()
  return (
    <>
      <Farewell />
      {session.entered && <p className="wp-note" role="status">Joining…</p>}
      <Section title="Rooms to join"><RoomList /></Section>
      <div className="wpp-foot"><BrowseActions /></div>
    </>
  )
}

function InRoom() {
  const navigate = useNavigate()
  const watchParty = useWatchParty()!
  const room = watchParty.room!
  const play = useRawPlay()
  const current = useCurrentWatchPartyRoom()
  const join = useJoinNotice()
  const openPlayer = () => play({ id: String(room.item_id), title: current.data?.item?.title ?? '' })
  const go = (to: string) => void slideTo(navigate, to, 'forward')
  return (
    <>
      <Section title="Now playing">
        <div className="wpp-now">
          <RoomNow onOpen={room.item_id !== null && !join.notice ? openPlayer : undefined} />
          {room.item_id !== null && (join.notice
            ? <button type="button" className="btn primary wpp-wide" onClick={join.join}>Join</button>
            : <button type="button" className="btn primary wpp-wide" onClick={openPlayer}>Open player</button>)}
        </div>
      </Section>
      <QueueBar />
      <Section title="Members">
        <MemberList className="wpp-list" panel />
      </Section>
      <MoreGroup group={{
        label: 'Room options',
        hideLabel: true,
        items: [
          { key: 'invite', label: 'Invite', icon: <InviteIcon />, navigates: true, onSelect: () => go('/watch-party/invite') },
          { key: 'settings', label: 'Settings', icon: <SlidersIcon />, navigates: true, onSelect: () => go('/watch-party/settings') },
        ],
      }} />
      <div className="wpp-foot"><RoomExit done={() => undefined} form="buttons" /></div>
    </>
  )
}

/** `#/watch-party`: the phone's page below, or the wide window's desk (desk/WatchPartyDesk.tsx). */
export function WatchPartyPage() {
  return usePhoneLayout() ? <PhonePage /> : <WatchPartyDesk />
}

function PhonePage() {
  const navigate = useNavigate()
  const watchParty = useWatchParty()
  const place = useWatchPartyPlace()
  const inRoom = !!watchParty?.room
  return (
    <ChromeProvider value={tokensChrome}>
      <div className="hm lgp">
        <TopBar onBack={place === 'top' ? () => closeWatchParty(navigate) : undefined} />
        <main className="wpp-main">
          <h1 className="wpp-title">{inRoom ? watchParty.room!.name : 'Watch Party'}</h1>
          {inRoom ? <InRoom /> : <OutOfRoom />}
        </main>
      </div>
    </ChromeProvider>
  )
}

/** `#/watch-party/invite`: dedicated Invite & share page, one step in from the room. */
export function WatchPartyInvitePage() {
  return (
    <SubPage title="Invite" backTo="/watch-party">
      <div className="wpp-stack"><InviteBody /></div>
    </SubPage>
  )
}

/** `#/watch-party/settings`: Room settings category list, drilling into one page per section. A member who is not the
    host can change only Device: the page shows its settings in place of a list of one. */
export function WatchPartySettingsPage() {
  const navigate = useNavigate()
  const watchParty = useWatchParty()
  const like = !!watchParty?.room && isHostLike(watchParty.room, findMe(watchParty.members, watchParty.memberId))
  const tabs = editableSettingsTabs(like)
  if (tabs.length === 1) return (
    <SubPage title="Room Settings" backTo="/watch-party">
      <div className="wpp-stack"><SettingsFields section={tabs[0]!.id} /></div>
    </SubPage>
  )
  return (
    <SubPage title="Room Settings" backTo="/watch-party">
      <MoreGroup group={{
        label: 'Room Settings',
        hideLabel: true,
        items: tabs.map((tab) => ({
          key: tab.id,
          label: tab.label,
          icon: tab.icon,
          navigates: true,
          onSelect: () => void slideTo(navigate, `/watch-party/settings/${tab.id}`, 'forward'),
        })),
      }} />
    </SubPage>
  )
}

/** `#/watch-party/settings/:section`: one Room settings section (`room`, `playback`, `device`) on its own page. */
export function WatchPartySettingsSectionPage() {
  const { section } = useParams()
  const watchParty = useWatchParty()
  const like = !!watchParty?.room && isHostLike(watchParty.room, findMe(watchParty.members, watchParty.memberId))
  const tabs = editableSettingsTabs(like)
  const tab = tabs.find((t) => t.id === section)
  if (watchParty?.room && !tab) return <Navigate to="/watch-party/settings" replace />
  return (
    <SubPage title={tab?.label ?? 'Room Settings'} backTo="/watch-party/settings">
      {tab && <div className="wpp-stack"><SettingsFields section={tab.id} /></div>}
    </SubPage>
  )
}
