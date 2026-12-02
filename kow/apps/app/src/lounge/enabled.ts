// Whether Lounge Rooms is on in this app, for each user on this device. Kept in localStorage (moss does not know it). On
// by default. While it is off the app opens no Lounge socket and shows no way into Lounge Rooms.
import { useSyncExternalStore } from 'react'
import { useAuth } from '@kow/shared'

const PREFIX = 'kownip.lounge.enabled.'
const keyOf = (user: string) => PREFIX + user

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

const subscribe = (l: () => void) => {
  // Another tab of this app changed it.
  const storage = (e: StorageEvent) => { if (e.key === null || e.key.startsWith(PREFIX)) l() }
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
