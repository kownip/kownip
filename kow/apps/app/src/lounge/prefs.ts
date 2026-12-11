import { defineKey, readStored, useStored, writeStored } from '@kow/shared'
import { APP_KEYS } from '../storageKeys'

/** Lounge settings of this device only, for every member (not the room's settings). Kept in localStorage. */
export interface LoungePrefs {
  /** Play a little faster or slower (up to 5%) to close a small gap to the room. Off: only seeks correct the gap. */
  nudge: boolean
  /** Debug: show the room's time. */
  showRoomTime: boolean
  /** Debug: show this device's gap to the room time (+ ahead, − behind). */
  showDelta: boolean
  /** Debug: show the rushing/dragging sync meter and live playback-rate nudge readout. */
  showSyncMeter: boolean
  /** Debug: where the debug readouts show: in the player next to the current time, or in the Lounge menu. */
  timePlace: 'player' | 'menu'
}

const DEFAULTS: LoungePrefs = { nudge: true, showRoomTime: false, showDelta: false, showSyncMeter: false, timePlace: 'player' }

/** Field by field: anything invalid is replaced by its default. */
const LOUNGE_PREFS = defineKey<LoungePrefs>(APP_KEYS.loungePrefs, DEFAULTS, (value) => {
  const raw = (typeof value === 'object' && value !== null ? value : {}) as Partial<LoungePrefs>
  return {
    nudge: typeof raw.nudge === 'boolean' ? raw.nudge : DEFAULTS.nudge,
    showRoomTime: raw.showRoomTime === true,
    showDelta: raw.showDelta === true,
    showSyncMeter: raw.showSyncMeter === true,
    timePlace: raw.timePlace === 'menu' ? 'menu' : 'player',
  }
})

/** The settings now (for code outside React, such as the driver). */
export const loungePrefs = (): LoungePrefs => readStored(LOUNGE_PREFS)

export const setLoungePrefs = (patch: Partial<LoungePrefs>): void => writeStored(LOUNGE_PREFS, { ...loungePrefs(), ...patch })

export const useLoungePrefs = (): LoungePrefs => useStored(LOUNGE_PREFS)[0]
