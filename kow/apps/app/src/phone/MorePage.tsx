// `#/more`: the phone's More tab. The account menu's items as a grouped list, under a card for the signed-in person.
import { Navigate, useNavigate } from 'react-router'
import { ACCOUNT_ITEMS, LoungeIcon, MoreGroup, MoreScreen, ProfileCard, slideTo, useAuth, useServerInfo, type MoreGroupData } from '@kow/shared'
import { loadAdmin } from '../adminChunk'
import { PREFERENCE_LINKS } from '../preferences/PreferencesPage'
import { WindowPhoneChrome, usePhoneLayout } from './PhoneChrome'
import './MorePage.css'

/** The groups of rows, in order: the preference pages; System for an admin; Lounge Rooms; then Sign out alone.
    Keyboard-only items (Shortcuts, the navigation hints) are left out: a phone has no keyboard. */
export function moreGroups({ admin, go, openSystem, openLounge, signOut }: { admin: boolean; go: (to: string) => void; openSystem: () => void; openLounge: () => void; signOut: () => void }): MoreGroupData[] {
  return [
    { label: 'Preferences', items: PREFERENCE_LINKS.map((link) => ({ key: link.to, label: link.label, icon: link.icon, navigates: true, onSelect: () => go(link.to) })) },
    ...(admin ? [{ label: 'Server', items: [{ key: 'system', label: ACCOUNT_ITEMS.settings.label, icon: ACCOUNT_ITEMS.settings.icon, navigates: true, onSelect: openSystem }] }] : []),
    { label: 'Watch together', items: [{ key: 'lounge', label: 'Lounge Rooms', icon: <LoungeIcon />, navigates: true, onSelect: openLounge }] },
    { label: 'Account', hideLabel: true, items: [{ key: 'sign-out', label: ACCOUNT_ITEMS.signOut.label, icon: ACCOUNT_ITEMS.signOut.icon, navigates: false, tone: 'danger' as const, onSelect: signOut }] },
  ]
}

export function MorePage() {
  const phone = usePhoneLayout()
  const navigate = useNavigate()
  const { state, signOut } = useAuth()
  const server = useServerInfo()
  if (!phone) return <Navigate to="/" replace />
  const user = state.status === 'signedIn' ? state.user : null
  const admin = !!user?.is_admin
  const name = user ? user.display_name || user.username : 'Account'
  const groups = moreGroups({
    admin,
    go: (to) => void slideTo(navigate, to, 'fade'),
    openSystem: () => void slideTo(navigate, '/admin/dashboard', 'forward', loadAdmin),
    openLounge: () => void slideTo(navigate, '/lounge', 'fade'),
    // As the account menu does: no question first.
    signOut: () => void signOut(),
  })
  return (
    <div className="mo">
      <WindowPhoneChrome />
      <main>
        <MoreScreen>
          <ProfileCard name={name} line={[user && user.display_name && user.display_name !== user.username ? `@${user.username}` : undefined, admin ? 'Admin' : 'User'].filter(Boolean).join(' · ')} note={server.data?.name} />
          {groups.map((group) => <MoreGroup key={group.label} group={group} />)}
        </MoreScreen>
      </main>
    </div>
  )
}
