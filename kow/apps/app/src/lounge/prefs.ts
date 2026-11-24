import { useSyncExternalStore } from 'react'

/** Lounge settings of this device only, for every member (not the room's settings). Kept in localStorage. */
export interface LoungePrefs {
  /** Play a little faster or slower (up to 5%) to close a small gap to the room. Off: only seeks correct the gap. */
  nudge: boolean
  /** Debug: show the room's time. */
  showRoomTime: boolean
  /** Debug: show this device's gap to the room time (+ ahead, − behind). */
  showDelta: boolean
  /** Debug: where the two show: in the player next to the current time, or in the Lounge menu. */
  timePlace: 'player' | 'menu'
}

const KEY = 'kownip.lounge.prefs'
const DEFAULTS: LoungePrefs = { nudge: true, showRoomTime: false, showDelta: false, timePlace: 'player' }

let current: LoungePrefs = read()
const listeners = new Set<() => void>()

function read(): LoungePrefs {
  try {
    const raw = JSON.parse(localStorage.getItem(KEY) ?? '{}') as Partial<LoungePrefs>
    return {
      nudge: typeof raw.nudge === 'boolean' ? raw.nudge : DEFAULTS.nudge,
      showRoomTime: raw.showRoomTime === true,
      showDelta: raw.showDelta === true,
      timePlace: raw.timePlace === 'menu' ? 'menu' : 'player',
    }
  } catch {
    return DEFAULTS
  }
}

/** The settings now (for code outside React, such as the driver). */
export const loungePrefs = (): LoungePrefs => current

export function setLoungePrefs(patch: Partial<LoungePrefs>): void {
  current = { ...current, ...patch }
  try { localStorage.setItem(KEY, JSON.stringify(current)) } catch { /* storage blocked: the change lasts until reload */ }
  for (const l of listeners) l()
}

/** Tests only: read the storage again. */
export function reloadLoungePrefs(): void {
  current = read()
  for (const l of listeners) l()
}

const subscribe = (l: () => void) => { listeners.add(l); return () => { listeners.delete(l) } }

export const useLoungePrefs = (): LoungePrefs => useSyncExternalStore(subscribe, loungePrefs)
