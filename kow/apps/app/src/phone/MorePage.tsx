// `#/more`: the phone's More tab. A card for the signed-in person, the Lounge Rooms card, then Settings (Preferences, and
// System for an admin) and Sign out. `#/more/preferences` and `#/more/system` are the Preferences and System lists, each a
// screen of its own one step in.
import { Navigate, useNavigate } from 'react-router'
import { ACCOUNT_ITEMS, MoreGroup, NavIcon, MoreScreen, ProfileCard, slideTo, useAuth, useServerInfo, useSignOut, type MoreGroupData } from '@kow/shared'
import { loadAdmin } from '../adminChunk'
import { NAV_GROUPS, NAV_GROUP_LABELS } from '../systemNav'
import { PREFERENCE_LINKS } from '../preferences/PreferencesPage'
import { closeMore } from './PhoneAccount'
import { MoreLounge } from './MoreLounge'
import { WindowPhoneChrome, usePhoneLayout } from './PhoneChrome'
import './MorePage.css'

export const MORE_PREFERENCES = '/more/preferences'
export const MORE_SYSTEM = '/more/system'

/** The groups of rows under the Lounge card, in order: Settings (Preferences; System for an admin), then Sign out alone. */
export function moreGroups({ admin, openPreferences, openSystem, signOut, signingOut = false }: { admin: boolean; openPreferences: () => void; openSystem: () => void; signOut: () => void; signingOut?: boolean }): MoreGroupData[] {
  return [
    { label: 'Settings', items: [
      { key: 'preferences', label: ACCOUNT_ITEMS.preferences.label, icon: ACCOUNT_ITEMS.preferences.icon, navigates: true, onSelect: openPreferences },
      ...(admin ? [{ key: 'system', label: ACCOUNT_ITEMS.settings.label, icon: ACCOUNT_ITEMS.settings.icon, navigates: true, onSelect: openSystem }] : []),
    ] },
    { label: 'Account', hideLabel: true, items: [{ key: 'sign-out', label: signingOut ? 'Signing out…' : ACCOUNT_ITEMS.signOut.label, disabled: signingOut, icon: ACCOUNT_ITEMS.signOut.icon, navigates: false, tone: 'danger' as const, onSelect: signOut }] },
  ]
}

/** The Preferences list: one row per preference page. Keyboard-only pages stay in, as they hold more than keys. */
export function preferenceGroups(go: (to: string) => void): MoreGroupData[] {
  return [{ label: 'Preferences', hideLabel: true, items: PREFERENCE_LINKS.map((link) => ({ key: link.to, label: link.label, icon: link.icon, navigates: true, onSelect: () => go(link.to) })) }]
}

/** The System list: every system page, in the side rail's groups (Media, Server, Diagnostics). `go` gets the app path. */
export function systemGroups(go: (to: string) => void): MoreGroupData[] {
  return NAV_GROUPS.map((group, n) => ({
    label: NAV_GROUP_LABELS[n] ?? 'More pages',
    items: group.map((item) => ({ key: item.to, label: item.label, icon: <NavIcon name={item.icon} />, navigates: true, onSelect: () => go(`/admin${item.to}`) })),
  }))
}

export function MorePage() {
  const phone = usePhoneLayout()
  const navigate = useNavigate()
  const { state } = useAuth()
  const leave = useSignOut()
  const server = useServerInfo()
  if (!phone) return <Navigate to="/" replace />
  const user = state.status === 'signedIn' ? state.user : null
  const admin = !!user?.is_admin
  const name = user ? user.display_name || user.username : 'Account'
  const groups = moreGroups({
    admin,
    // The tab bar does not change inside More (its lists and their pages), so these moves do not animate.
    openPreferences: () => void navigate(MORE_PREFERENCES),
    openSystem: () => void navigate(MORE_SYSTEM),
    // As the account menu does: no question first.
    signOut: leave.signOut,
    signingOut: leave.busy,
  })
  // The top bar's mark is Back here: More opens from the avatar too, so Back returns to where it was opened.
  const back = () => closeMore(navigate)
  return (
    <div className="mo">
      <WindowPhoneChrome onBack={back} />
      <main className="mo-main">
        <MoreScreen>
          <ProfileCard name={name} line={[user && user.display_name && user.display_name !== user.username ? `@${user.username}` : undefined, admin ? 'Admin' : 'User'].filter(Boolean).join(' · ')} note={server.data?.name} />
          <MoreLounge onOpen={() => void slideTo(navigate, '/lounge', 'fade')} />
          {groups.map((group) => <MoreGroup key={group.label} group={group} />)}
        </MoreScreen>
      </main>
    </div>
  )
}

/** `#/more/preferences`: the preference pages as a list, one screen in from More. Back (top left) goes back to More. */
export function MorePreferencesPage() {
  const phone = usePhoneLayout()
  const navigate = useNavigate()
  if (!phone) return <Navigate to="/preferences" replace />
  const back = () => void navigate('/more')
  return (
    <div className="mo">
      <WindowPhoneChrome onBack={back} />
      <main className="mo-main">
        <MoreScreen title="Preferences">
          {preferenceGroups((to) => void navigate(to)).map((group) => <MoreGroup key={group.label} group={group} />)}
        </MoreScreen>
      </main>
    </div>
  )
}

/** `#/more/system`: the system pages as a list, one screen in from More (an admin only). Back goes back to More; a row
    opens its page in the portal, whose Back returns here. */
export function MoreSystemPage() {
  const phone = usePhoneLayout()
  const navigate = useNavigate()
  const { state } = useAuth()
  if (!phone) return <Navigate to="/admin/dashboard" replace />
  if (state.status === 'signedIn' && !state.user.is_admin) return <Navigate to="/more" replace />
  const back = () => void navigate('/more')
  return (
    <div className="mo">
      <WindowPhoneChrome onBack={back} />
      <main className="mo-main">
        <MoreScreen title="System">
          {systemGroups((to) => void loadAdmin().catch(() => undefined).then(() => navigate(to))).map((group) => <MoreGroup key={group.label} group={group} />)}
        </MoreScreen>
      </main>
    </div>
  )
}
