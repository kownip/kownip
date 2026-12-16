// Two Watch Together settings for each user on this device, kept in localStorage (moss does not know them). Enabled: on by
// default; while it is off the app opens no Watch Together socket and shows no way into Watch Together. Place: where it sits on a
// phone, in the bottom bar (default) or the top bar.
import { defineKeys, defineTextKey, readStored, useAuth, useStored, writeStored } from '@kow/shared'
import { APP_KEYS } from '../storageKeys'

/** Where Watch Together sits on a phone: a tab in the bottom bar, or a button in the top bar. */
export type WatchTogetherPlace = 'top' | 'bottom'

/** On unless this user turned it off ('false'). A missing or unknown value is on. */
const enabledKey = defineKeys((user) => defineTextKey(APP_KEYS.watchTogetherEnabledPrefix + user, true, (v) => v !== 'false', (on) => (on ? 'true' : 'false')))
/** The bottom bar unless this user chose the top bar ('top'). */
const placeKey = defineKeys((user) => defineTextKey<WatchTogetherPlace>(APP_KEYS.watchTogetherPlacePrefix + user, 'bottom', (v) => (v === 'top' ? 'top' : 'bottom'), (place) => place))

/** Without a user (signed out) it is on. */
export const watchTogetherEnabled = (user: string | null): boolean => !user || readStored(enabledKey(user))

export const setWatchTogetherEnabled = (user: string, on: boolean): void => writeStored(enabledKey(user), on)

/** Without a user, or with storage blocked, it is the bottom bar. */
export const watchTogetherPlace = (user: string | null): WatchTogetherPlace => (user ? readStored(placeKey(user)) : 'bottom')

export const setWatchTogetherPlace = (user: string, place: WatchTogetherPlace): void => writeStored(placeKey(user), place)

/** The signed-in user's id as the store keys it, or null. */
export function useUserKey(): string | null {
  const { state } = useAuth()
  return state.status === 'signedIn' ? String(state.user.id) : null
}

/** Whether Watch Together is on for the signed-in user. */
export function useWatchTogetherEnabled(): boolean {
  const user = useUserKey()
  const [on] = useStored(enabledKey(user ?? ''))
  return !user || on
}

/** Where Watch Together sits on a phone for the signed-in user. */
export function useWatchTogetherPlace(): WatchTogetherPlace {
  const user = useUserKey()
  const [place] = useStored(placeKey(user ?? ''))
  return user ? place : 'bottom'
}
