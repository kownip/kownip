import { useSyncExternalStore } from 'react'

/** What a swipe across an episode row can do. */
export type SwipeAction = 'none' | 'play' | 'restart' | 'watched' | 'search'
/** A swipe's direction and reach. `left` moves the row to the left (the action shows at the right edge); `long` is a
    swipe pulled past the second threshold. */
export type SwipeSlot = 'left-short' | 'left-long' | 'right-short' | 'right-long'
export type SwipeSettings = Record<SwipeSlot, SwipeAction>

export const SWIPE_SLOTS: SwipeSlot[] = ['left-short', 'left-long', 'right-short', 'right-long']
export const SWIPE_ACTIONS: SwipeAction[] = ['none', 'play', 'restart', 'watched', 'search']
/** The names in Preferences. Search is for administrators; for anyone else it does nothing. */
export const SWIPE_ACTION_NAMES: Record<SwipeAction, string> = {
  none: 'Nothing',
  play: 'Play or resume',
  restart: 'Play from beginning',
  watched: 'Mark watched or unwatched',
  search: 'Automatic Search (administrators)',
}

export const DEFAULT_SWIPES: SwipeSettings = { 'right-short': 'play', 'right-long': 'restart', 'left-short': 'watched', 'left-long': 'search' }

const KEY = 'kow-swipe-actions'
const CHANGED = 'kow:swipe-actions'

/** The swipe settings of this browser, each slot checked, defaults for anything missing or unknown. needs moss: a
    per-user preference, kept in this browser for now (as the poster size). */
export function readSwipes(): SwipeSettings {
  let saved: Partial<Record<string, unknown>> = {}
  try { saved = JSON.parse(localStorage.getItem(KEY) ?? '{}') ?? {} } catch { /* a broken value keeps the defaults */ }
  const out = { ...DEFAULT_SWIPES }
  for (const slot of SWIPE_SLOTS) {
    const v = saved[slot]
    if (SWIPE_ACTIONS.includes(v as SwipeAction)) out[slot] = v as SwipeAction
  }
  return out
}

export function saveSwipe(slot: SwipeSlot, action: SwipeAction) {
  const next = { ...readSwipes(), [slot]: action }
  try { localStorage.setItem(KEY, JSON.stringify(next)) } catch { /* blocked storage keeps the defaults */ }
  cached = undefined
  window.dispatchEvent(new Event(CHANGED))
}

// One object per stored value, so useSyncExternalStore sees a stable snapshot.
let cached: { raw: string | null; value: SwipeSettings } | undefined
function snapshot(): SwipeSettings {
  let raw: string | null = null
  try { raw = localStorage.getItem(KEY) } catch { /* no storage */ }
  if (!cached || cached.raw !== raw) cached = { raw, value: readSwipes() }
  return cached.value
}
function subscribe(notify: () => void) {
  window.addEventListener(CHANGED, notify)
  window.addEventListener('storage', notify)
  return () => { window.removeEventListener(CHANGED, notify); window.removeEventListener('storage', notify) }
}

/** The swipe settings, updated when Preferences (or another tab) changes them. */
export function useSwipes(): SwipeSettings {
  return useSyncExternalStore(subscribe, snapshot, () => DEFAULT_SWIPES)
}
