import { defineKey, readStored, useStored, writeStored } from '@kow/shared'
import { APP_KEYS } from '../storageKeys'

/** Watch Party settings of this device only, for every member (not the room's settings). Kept in localStorage. */
export interface WatchPartyPrefs {
  /** Play a little faster or slower (up to 5%) to close a small gap to the room. Off: only seeks correct the gap. */
  nudge: boolean
  /** Debug: show the room's time. */
  showRoomTime: boolean
  /** Debug: show this device's gap to the room time (+ ahead, − behind). */
  showDelta: boolean
  /** Debug: show the rushing/dragging sync meter and live playback-rate nudge readout. */
  showSyncMeter: boolean
  /** Debug: where the debug readouts show: in the player next to the current time, or in the Watch Party menu. */
  timePlace: 'player' | 'menu'
}

const DEFAULTS: WatchPartyPrefs = { nudge: true, showRoomTime: false, showDelta: false, showSyncMeter: false, timePlace: 'player' }

/** Field by field: anything invalid is replaced by its default. */
const WATCH_PARTY_PREFS = defineKey<WatchPartyPrefs>(APP_KEYS.watchPartyPrefs, DEFAULTS, (value) => {
  const raw = (typeof value === 'object' && value !== null ? value : {}) as Partial<WatchPartyPrefs>
  return {
    nudge: typeof raw.nudge === 'boolean' ? raw.nudge : DEFAULTS.nudge,
    showRoomTime: raw.showRoomTime === true,
    showDelta: raw.showDelta === true,
    showSyncMeter: raw.showSyncMeter === true,
    timePlace: raw.timePlace === 'menu' ? 'menu' : 'player',
  }
})

/** The settings now (for code outside React, such as the driver). */
export const watchPartyPrefs = (): WatchPartyPrefs => readStored(WATCH_PARTY_PREFS)

export const setWatchPartyPrefs = (patch: Partial<WatchPartyPrefs>): void => writeStored(WATCH_PARTY_PREFS, { ...watchPartyPrefs(), ...patch })

export const useWatchPartyPrefs = (): WatchPartyPrefs => useStored(WATCH_PARTY_PREFS)[0]
