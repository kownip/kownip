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

/** One widget of the Dashboard as it is saved: what it is, its size, and its own choice (a range) when it has one. The
    names are the portal's (`admin/pages/dashboard/catalog.ts`); here they are only text, so a name that this version does
    not know is kept, not lost. */
export interface SavedWidget { id: string; size: string; option?: string }

/** The most widgets a layout holds, and how its names are written: what moss accepts. */
export const MAX_WIDGETS = 60
const NAME = /^[A-Za-z0-9_-]{1,32}$/
const OPTION = /^[A-Za-z0-9_-]{1,128}$/

/** A saved layout, or undefined when it is not a list. An entry that is damaged is left out; the others stay. */
export function parseDashboard(raw: unknown): SavedWidget[] | undefined {
  if (!Array.isArray(raw)) return undefined
  return raw.flatMap((entry: unknown): SavedWidget[] => {
    if (typeof entry !== 'object' || entry === null) return []
    const { id, size, option } = entry as Record<string, unknown>
    if (typeof id !== 'string' || !NAME.test(id) || typeof size !== 'string' || !NAME.test(size)) return []
    return [typeof option === 'string' && OPTION.test(option) ? { id, size, option } : { id, size }]
  }).slice(0, MAX_WIDGETS)
}

/** The widgets of the Dashboard, in order. `null`: this person never changed them, so the Dashboard shows its first layout. */
export const DASHBOARD = defineKey<SavedWidget[] | null>('kow.admin.dashboard.layout', null, parseDashboard)

/** Whether the advanced settings show: '1' or '0' as plain text. */
export const SETTINGS_ADVANCED = defineTextKey('kow.settings.advanced', false, (v) => v === '1', (on) => (on ? '1' : '0'))
