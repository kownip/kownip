// Two Lounge Rooms settings for each user on this device, kept in localStorage (moss does not know them). Enabled: on by
// default; while it is off the app opens no Lounge socket and shows no way into Lounge Rooms. Place: where it sits on a
// phone, in the bottom bar (default) or the top bar.
import { useSyncExternalStore } from 'react'
import { useAuth } from '@kow/shared'

const PREFIX = 'kownip.lounge.enabled.'
const keyOf = (user: string) => PREFIX + user
const PLACE_PREFIX = 'kownip.lounge.place.'

/** Where Lounge Rooms sits on a phone: a tab in the bottom bar, or a button in the top bar. */
export type LoungePlace = 'top' | 'bottom'

const listeners = new Set<() => void>()

/** On unless this user turned it off. A missing or unknown value is on. Without a user (signed out) it is on. */
export function loungeEnabled(user: string | null): boolean {
  if (!user) return true
  try {
    return localStorage.getItem(keyOf(user)) !== 'false'
  } catch {
    return true // storage blocked: the default
  }
}

export function setLoungeEnabled(user: string, on: boolean): void {
  try { localStorage.setItem(keyOf(user), on ? 'true' : 'false') } catch { /* storage blocked: nothing is kept */ }
  for (const l of listeners) l()
}

/** The bottom bar unless this user chose the top bar. Without a user, or with storage blocked, it is the bottom bar. */
export function loungePlace(user: string | null): LoungePlace {
  if (!user) return 'bottom'
  try {
    return localStorage.getItem(PLACE_PREFIX + user) === 'top' ? 'top' : 'bottom'
  } catch {
    return 'bottom'
  }
}

export function setLoungePlace(user: string, place: LoungePlace): void {
  try { localStorage.setItem(PLACE_PREFIX + user, place) } catch { /* storage blocked: nothing is kept */ }
  for (const l of listeners) l()
}

const subscribe = (l: () => void) => {
  // Another tab of this app changed it.
  const storage = (e: StorageEvent) => { if (e.key === null || e.key.startsWith(PREFIX) || e.key.startsWith(PLACE_PREFIX)) l() }
  listeners.add(l)
  window.addEventListener('storage', storage)
  return () => { listeners.delete(l); window.removeEventListener('storage', storage) }
}

/** The signed-in user's id as the store keys it, or null. */
export function useUserKey(): string | null {
  const { state } = useAuth()
  return state.status === 'signedIn' ? String(state.user.id) : null
}

/** Whether Lounge Rooms is on for the signed-in user. */
export function useLoungeEnabled(): boolean {
  const user = useUserKey()
  return useSyncExternalStore(subscribe, () => loungeEnabled(user))
}

/** Where Lounge Rooms sits on a phone for the signed-in user. */
export function useLoungePlace(): LoungePlace {
  const user = useUserKey()
  return useSyncExternalStore(subscribe, () => loungePlace(user))
}
