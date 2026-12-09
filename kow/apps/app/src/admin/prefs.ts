import { readStored, useStored, writeStored } from '@kow/shared'
import { PREFS, type Prefs } from '../portalPrefs'

export { DEFAULT_PREFS, type Prefs, type RefreshSeconds } from '../portalPrefs'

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
