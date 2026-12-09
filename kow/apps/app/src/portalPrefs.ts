import { defineKey, defineTextKey } from '@kow/shared'

/* The admin portal's settings that follow the user to every device (moss key `admin-portal`). They are defined here, not
   in `admin/`, because the viewer's preference follower reads and writes them and cannot import the portal chunk. */

/** Seconds between refreshes of the lists KOW polls; 0 is off. */
export type RefreshSeconds = 0 | 5 | 15 | 60
export interface Prefs { refreshSeconds: RefreshSeconds }
export const DEFAULT_PREFS: Prefs = { refreshSeconds: 5 }

export const isRefresh = (value: unknown): value is RefreshSeconds =>
  value === 0 || value === 5 || value === 15 || value === 60

/** Field by field: anything invalid is replaced by its default. */
export const PREFS = defineKey<Prefs>('kow.prefs', DEFAULT_PREFS, (raw) => {
  const stored = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>
  return { refreshSeconds: isRefresh(stored.refreshSeconds) ? stored.refreshSeconds : DEFAULT_PREFS.refreshSeconds }
})

/** Whether the advanced settings show: '1' or '0' as plain text. */
export const SETTINGS_ADVANCED = defineTextKey('kow.settings.advanced', false, (v) => v === '1', (on) => (on ? '1' : '0'))
