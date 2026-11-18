import { BrowseIcon } from '../icons/BrowseIcon'
import { SearchIcon } from '../icons/SearchIcon'
import { SettingsIcon } from '../icons/SettingsIcon'
import { ShortcutsIcon } from '../icons/ShortcutsIcon'
import { SignOutIcon } from '../icons/SignOutIcon'
import { UserIcon } from '../icons/UserIcon'

/** The account menu's items, so every header names and draws them the same. The menu lists what the app's side
    rail does: Search, Browse, Shortcuts, then Preferences, System (admin only), then Sign out.
    Shortcuts and pins and Change password live on the user preferences page. */
export const ACCOUNT_ITEMS = {
  search: { label: 'Search', icon: <SearchIcon />, to: '/search' },
  browse: { label: 'Browse', icon: <BrowseIcon />, to: '/library' },
  shortcuts: { label: 'Shortcuts', icon: <ShortcutsIcon />, to: '/shortcuts' },
  preferences: { label: 'Preferences', icon: <UserIcon />, to: '/preferences' },
  settings: { label: 'System', icon: <SettingsIcon /> },
  signOut: { label: 'Sign out', icon: <SignOutIcon /> },
} as const
