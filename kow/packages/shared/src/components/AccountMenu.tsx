import { useEffect, useState } from 'react'
import { useAuth } from '../api/auth'
import { ACCOUNT_ITEMS } from './accountItems'
import { Avatar } from './Avatar'
import { Menu, type MenuEntry } from './Menu'

/** The header's account button and its menu, the same in the app and the system portal: every page of the app
    (Search, Browse, Shortcuts, Preferences), then System, then Sign out. `navigate` takes an app path; each side
    says where System goes (its own routing), and leaving `onSettings` out hides System from someone who cannot
    manage the server. */
export function AccountMenu({ navigate, onSettings, keyboardNavigation }: { navigate: (to: string) => void; onSettings?: () => void; keyboardNavigation?: boolean }) {
  const { state, signOut } = useAuth()
  const [navigationHint, setNavigationHint] = useState<boolean | undefined>(undefined)
  useEffect(() => {
    const onHint = (event: Event) => setNavigationHint((event as CustomEvent<boolean>).detail)
    document.addEventListener('kow:go-hints', onHint)
    return () => document.removeEventListener('kow:go-hints', onHint)
  }, [])
  const user = state.status === 'signedIn' ? state.user : null
  const name = user ? user.display_name || user.username : 'Account'
  // The sign-in answer carries only whether the person administers the server; role names need an admin call.
  const role = user?.is_admin ? 'Administrator' : 'Member'
  const items: MenuEntry[] = [
    ...([ACCOUNT_ITEMS.search, ACCOUNT_ITEMS.browse, ACCOUNT_ITEMS.shortcuts] as const).map((item) => ({ label: item.label, icon: item.icon, shortcut: item === ACCOUNT_ITEMS.browse ? (navigationHint ? 'L' : 'G then L') : undefined, onSelect: () => navigate(item.to) })),
    'separator',
    { label: ACCOUNT_ITEMS.preferences.label, icon: ACCOUNT_ITEMS.preferences.icon, shortcut: navigationHint ? ',' : 'G then , · ,', onSelect: () => navigate(ACCOUNT_ITEMS.preferences.to) },
    ...(onSettings ? ['separator' as const, { ...ACCOUNT_ITEMS.settings, shortcut: navigationHint ? '.' : 'G then . · .', onSelect: onSettings }] : []),
    'separator',
    { ...ACCOUNT_ITEMS.signOut, onSelect: () => void signOut() },
  ]
  return (
    <Menu
      label="Account"
      navigationHint={navigationHint}
      openOnFocus={keyboardNavigation}
      returnOnFirstUp={keyboardNavigation}
      triggerClassName="account-btn"
      triggerLabel="Account menu"
      header={
        <>
          <div className="who">
            <span>{name}</span>
            <span className="role">{role}</span>
          </div>
          <div className="sep" role="separator" />
        </>
      }
      items={items}
    >
      <Avatar name={name} />
    </Menu>
  )
}
