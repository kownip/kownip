import { afterEach, expect, test } from 'vitest'
import { APP_KEYS } from '../storageKeys'
import { watchPartyPrefs, setWatchPartyPrefs } from './prefs'

afterEach(() => localStorage.clear())

test('the settings are the defaults until set, and a stored value that is not valid falls back field by field', () => {
  expect(watchPartyPrefs()).toEqual({ nudge: true, showRoomTime: false, showDelta: false, showSyncMeter: false, timePlace: 'player' })
  setWatchPartyPrefs({ timePlace: 'menu' })
  expect(watchPartyPrefs().timePlace).toBe('menu')
  // An old browser can still hold `layout` (the Theatre layout was removed): it is dropped.
  localStorage.setItem(APP_KEYS.watchPartyPrefs, JSON.stringify({ layout: 'theatre', timePlace: 'side', nudge: false }))
  expect(watchPartyPrefs()).toEqual({ nudge: false, showRoomTime: false, showDelta: false, showSyncMeter: false, timePlace: 'player' })
})
