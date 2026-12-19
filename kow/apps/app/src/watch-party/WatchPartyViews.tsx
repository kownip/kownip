// The Watch Party widget's panel and the room view. The other views (rooms to join, members, settings, invite) are in views/.
import { useContext, useEffect, useRef, useState } from 'react'
import { InviteIcon, SlidersIcon, usePhone } from '@kow/shared'
import { useOpenItem } from '../player/context'
import { noTitle, sameId } from './roster'
import { useWatchPartySession } from './session'
import { useWatchParty } from './useWatchParty'
import { RoomClock } from './RoomClock'
import { SettingsFields, SettingsList, SettingsView, useSettingsTabs, type SettingsSection } from './views/RoomSettings'
import { InviteBody, InviteView } from './views/Invite'
import { Joining, SheetHeadContext, useSheetHead } from './views/sheetHead'
import { Browse } from './views/Browse'
import { LeaveRoom } from './views/Exit'
import { IconAct, NowPlaying } from './views/NowPlaying'
import { MemberList } from './views/Members'
import { RoomHome } from './views/RoomHome'
import { QueueBar } from './desk/QueueBar'
import { Launcher } from './views/Launcher'

export function WatchPartyPanel({ onClose, variant }: { onClose: () => void; variant: 'header' | 'player' }) {
  const watchParty = useWatchParty()
  const session = useWatchPartySession()
  const phone = usePhone()
  const inSheet = !!useContext(SheetHeadContext)
  // The header menu on a wide window is the launcher; the phone sheet and the player's menu keep the full views.
  if (variant === 'header' && !phone) return <Launcher onClose={onClose} />
  if (watchParty?.room) return inSheet ? <RoomSheet onClose={onClose} variant={variant} /> : <RoomMenu onClose={onClose} />
  if (session.entered) return <Joining />
  return <Browse />
}

/* ---- the phone drawer ---- */

type Page = 'main' | 'invite' | 'settings' | SettingsSection

/** The page that Back opens. */
const UP: Record<Exclude<Page, 'main'>, Page> = { invite: 'main', settings: 'main', room: 'settings', playback: 'settings', device: 'settings' }

/** The room in the phone drawer: the room, then one page for Invite, for the settings list and for each section of it. A page comes in
    from the side it lies on. Going in puts the focus at the start of the page; Back puts it on the control that opened the page. */
function RoomSheet({ onClose, variant }: { onClose: () => void; variant: 'header' | 'player' }) {
  const room = useWatchParty()!.room!
  const tabs = useSettingsTabs()
  const [at, setAt] = useState<{ page: Page; from?: Page }>({ page: 'main' })
  // A host who became a guest has no page for the room's own settings.
  const lost = (at.page === 'room' || at.page === 'playback') && !tabs.some((t) => t.id === at.page)
  const page = lost ? 'settings' : at.page
  const { from } = at
  const moved = page !== 'main' && from === UP[page] ? 'forward' : from ? 'back' : undefined
  const go = (next: Page) => setAt({ page: next, from: page })
  const up = page === 'main' ? undefined : () => go(UP[page])
  const tab = tabs.find((t) => t.id === page)
  const title = page === 'main' ? room.name : page === 'invite' ? 'Invite' : tab?.label ?? 'Room Settings'
  // In the main page the drawer's header has Settings. Every member opens it: their device's settings and Leave are there.
  useSheetHead({ title, back: up, settings: page === 'main' ? () => go('settings') : undefined, focusSettings: page === 'main' && from === 'settings' })

  const box = useRef<HTMLElement>(null)
  useEffect(() => {
    const el = box.current
    if (!el || !from) return
    const body = el.closest('.drawer-body')
    if (body) body.scrollTop = 0
    // Back on the main page from Settings: the drawer's header focuses its Settings button.
    if (moved === 'back' && page === 'main' && from === 'settings') return
    const opener = moved === 'back' ? el.querySelector<HTMLElement>(`[data-key="${from}"]`) : null
    ;(opener ?? el).focus()
  }, [page, from, moved])

  return (
    <section key={page} ref={box} className="wp-view wp-page" data-moved={moved} aria-label={title} tabIndex={-1}>
      {page === 'main' ? <RoomHome place={variant === 'player' ? 'player' : 'drawer'} onInvite={() => go('invite')} done={onClose} />
        : page === 'invite' ? <InviteBody />
        : tab ? <SettingsFields section={tab.id} />
        : <SettingsList onPick={go} done={onClose} />}
    </section>
  )
}

/* ---- the player's menu on a wide window ---- */

function RoomMenu({ onClose }: { onClose: () => void }) {
  const [view, setView] = useState<'main' | 'settings' | 'invite'>('main')
  if (view === 'settings') return <SettingsView onBack={() => setView('main')} />
  if (view === 'invite') return <InviteView onBack={() => setView('main')} />
  return <RoomView onView={setView} onClose={onClose} />
}

function RoomView({ onView, onClose }: { onView: (v: 'settings' | 'invite') => void; onClose: () => void }) {
  const watchParty = useWatchParty()!
  const openItem = useOpenItem()
  const room = watchParty.room!
  const empty = noTitle(room)

  return (
    <section className="wp-view" aria-label={room.name}>
      {!empty && !sameId(room.item_id, openItem) ? (
        <NowPlaying />
      ) : (
        <div className="wp-room-header">
          <h2 className="wp-room-name">{room.name}</h2>
          {empty && watchParty.stoppedBy && <span className="wp-note-small" role="status">{watchParty.stoppedBy} stopped the video</span>}
        </div>
      )}
      <RoomClock place="menu" />
      <QueueBar />
      <MemberList />
      <div className="wp-bar">
        <span className="wp-bar-side">
          <IconAct label="Invite" onClick={() => onView('invite')}><InviteIcon /></IconAct>
        </span>
        <button type="button" className="btn wp-bar-settings" onClick={() => onView('settings')}><SlidersIcon />Settings</button>
        <span className="wp-bar-side wp-bar-end"><LeaveRoom form="icon" done={onClose} /></span>
      </div>
    </section>
  )
}
