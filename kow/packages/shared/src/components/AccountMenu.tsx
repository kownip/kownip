import { useAuth } from '../api/auth'
import { ACCOUNT_ITEMS } from './accountItems'
import { Avatar } from './Avatar'
import { Menu, type MenuEntry } from './Menu'

/** The header's account button and its menu, the same in the app and the admin portal. Each side says where
    these go (its own routing); leave `onSettings` out to hide
    Administration from someone who cannot manage the server. */
export function AccountMenu({ onPreferences, onKeyboard, onSettings, keyboardNavigation }: { onPreferences: () => void; onKeyboard: () => void; onSettings?: () => void; keyboardNavigation?: boolean }) {
  const { state, signOut } = useAuth()
  const user = state.status === 'signedIn' ? state.user : null
  const name = user ? user.display_name || user.username : 'Account'
  // The sign-in answer carries only whether the person administers the server; role names need an admin call.
  const role = user?.is_admin ? 'Administrator' : 'Member'
  const items: MenuEntry[] = [
    { ...ACCOUNT_ITEMS.preferences, onSelect: onPreferences },
    { ...ACCOUNT_ITEMS.keyboard, onSelect: onKeyboard },
    'separator',
    ...(onSettings ? [{ ...ACCOUNT_ITEMS.settings, onSelect: onSettings }] : []),
    'separator',
    { ...ACCOUNT_ITEMS.signOut, onSelect: () => void signOut() },
  ]
  return (
    <Menu
      label="Account"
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
