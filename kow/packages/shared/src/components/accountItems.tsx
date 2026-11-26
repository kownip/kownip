import { useState } from 'react'
import { useAuth } from '../api/auth'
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

/** Sign out for a menu entry or a More row. While moss ends the session the entry is disabled and reads "Signing out…".
    `label` is the text to show; `busy` disables the entry. */
export function useSignOut(): { busy: boolean; label: string; signOut: () => void } {
  const auth = useAuth()
  const [busy, setBusy] = useState(false)
  const signOut = () => {
    if (busy) return
    setBusy(true)
    // The session is dropped here even when the call fails (AuthProvider), so a failure needs no message.
    void auth.signOut().catch(() => undefined).finally(() => setBusy(false))
  }
  return { busy, label: busy ? 'Signing out…' : ACCOUNT_ITEMS.signOut.label, signOut }
}
