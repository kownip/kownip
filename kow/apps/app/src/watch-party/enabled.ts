// Two Watch Party settings for each user on this device, kept in localStorage (moss does not know them). Enabled: on by
// default; while it is off the app opens no Watch Party socket and shows no way into Watch Party. Place: where it sits on a
// phone, in the bottom bar (default) or the top bar.
import { defineKeys, defineTextKey, readStored, useAuth, useStored, writeStored } from '@kow/shared'
import { APP_KEYS } from '../storageKeys'

/** Where Watch Party sits on a phone: a tab in the bottom bar, or a button in the top bar. */
export type WatchPartyPlace = 'top' | 'bottom'

/** On unless this user turned it off ('false'). A missing or unknown value is on. */
const enabledKey = defineKeys((user) => defineTextKey(APP_KEYS.watchPartyEnabledPrefix + user, true, (v) => v !== 'false', (on) => (on ? 'true' : 'false')))
/** The bottom bar unless this user chose the top bar ('top'). */
const placeKey = defineKeys((user) => defineTextKey<WatchPartyPlace>(APP_KEYS.watchPartyPlacePrefix + user, 'bottom', (v) => (v === 'top' ? 'top' : 'bottom'), (place) => place))

/** Without a user (signed out) it is on. */
export const watchPartyEnabled = (user: string | null): boolean => !user || readStored(enabledKey(user))

export const setWatchPartyEnabled = (user: string, on: boolean): void => writeStored(enabledKey(user), on)

/** Without a user, or with storage blocked, it is the bottom bar. */
export const watchPartyPlace = (user: string | null): WatchPartyPlace => (user ? readStored(placeKey(user)) : 'bottom')

export const setWatchPartyPlace = (user: string, place: WatchPartyPlace): void => writeStored(placeKey(user), place)

/** The signed-in user's id as the store keys it, or null. */
export function useUserKey(): string | null {
  const { state } = useAuth()
  return state.status === 'signedIn' ? String(state.user.id) : null
}

/** Whether Watch Party is on for the signed-in user. */
export function useWatchPartyEnabled(): boolean {
  const user = useUserKey()
  const [on] = useStored(enabledKey(user ?? ''))
  return !user || on
}

/** Where Watch Party sits on a phone for the signed-in user. */
export function useWatchPartyPlace(): WatchPartyPlace {
  const user = useUserKey()
  const [place] = useStored(placeKey(user ?? ''))
  return user ? place : 'bottom'
}
