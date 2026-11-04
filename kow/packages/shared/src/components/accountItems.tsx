import { KeyboardIcon } from '../icons/KeyboardIcon'
import { SettingsIcon } from '../icons/SettingsIcon'
import { SignOutIcon } from '../icons/SignOutIcon'
import { UserIcon } from '../icons/UserIcon'

/** The account menu's items, so the app's header and the admin portal name and draw them the same. Each side
    lays them out in its own menu: Preferences and Keyboard shortcuts, then Administration (admin only), then Sign out.
    Shortcuts and pins and Change password live on the user preferences page. */
export const ACCOUNT_ITEMS = {
  preferences: { label: 'Preferences', icon: <UserIcon /> },
  keyboard: { label: 'Keyboard shortcuts', icon: <KeyboardIcon /> },
  settings: { label: 'Administration', icon: <SettingsIcon /> },
  signOut: { label: 'Sign out', icon: <SignOutIcon /> },
} as const
