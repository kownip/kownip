import { defineKey, readStored, useStored, writeStored } from '@kow/shared'
import { ADMIN_KEYS } from './storageKeys'

/** Seconds between refreshes of the lists KOW polls; 0 is off. */
export type RefreshSeconds = 0 | 5 | 15 | 60
export interface Prefs { refreshSeconds: RefreshSeconds }
export const DEFAULT_PREFS: Prefs = { refreshSeconds: 5 }

const isRefresh = (value: unknown): value is RefreshSeconds =>
  value === 0 || value === 5 || value === 15 || value === 60

/** Field by field: anything invalid is replaced by its default. */
const PREFS = defineKey<Prefs>(ADMIN_KEYS.prefs, DEFAULT_PREFS, (raw) => {
  const stored = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>
  return { refreshSeconds: isRefresh(stored.refreshSeconds) ? stored.refreshSeconds : DEFAULT_PREFS.refreshSeconds }
})

/** The current preferences. The same object until something changes. */
export const getPrefs = (): Prefs => readStored(PREFS)

/** Change some preferences: saved to this browser and announced. A blocked store never throws. */
export const setPrefs = (patch: Partial<Prefs>): void => writeStored(PREFS, { ...getPrefs(), ...patch })

/** The preferences, and the setter. Re-renders when they change in this tab or another. */
export function usePrefs(): readonly [Prefs, typeof setPrefs] {
  const [prefs] = useStored(PREFS)
  return [prefs, setPrefs]
}

/** How often the lists and the dashboard refetch, or `false` when the person turned refresh off. */
export function useRefreshInterval(): number | false {
  const [prefs] = usePrefs()
  return prefs.refreshSeconds === 0 ? false : prefs.refreshSeconds * 1000
}
