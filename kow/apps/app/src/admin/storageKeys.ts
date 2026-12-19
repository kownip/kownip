import { defineKey } from '@kow/shared'
import { PREFS } from '../portalPrefs'

export { SETTINGS_ADVANCED } from '../portalPrefs'

/** The admin portal's localStorage keys, as they have always been written (a saved setting survives only if its key
    string and its shape stay as they are). Only the portal imports this file. */
export const ADMIN_KEYS = {
  prefs: PREFS.key,
} as const

/** One key for each table's column choices and widths (JSON: `{ v, hidden, widths }`). */
export const ADMIN_TABLES = {
  apps: 'kow.apps.table',
  jobs: 'kow.jobs.table',
  issues: 'kow.issues.table',
  users: 'kow.users.table',
  logs: 'kow.logs.table',
  accessKeys: 'kow.access-keys.table',
  downloadQueue: 'kow.admin.download.queue.table',
  heldReleases: 'kow.admin.download.held.table',
  downloadHistory:'kow.admin.download.history.table',
  downloaderQueue: 'kow.admin.downloader.queue.table',
  downloaderTorrents: 'kow.admin.downloader.torrents.table',
  downloaderStreams: 'kow.admin.downloader.streams.table',
  acquisitionBlocklist: 'kow.admin.acquisition.blocklist.table',
  requestsWaiting: 'kow.admin.requests.waiting.table',
  requestsAll: 'kow.admin.requests.all.table',
  profiles: 'kow.admin.profiles.table',
  formats: 'kow.admin.formats.table',
} as const

const ruleView = (key: string) => defineKey<'cards' | 'table'>(key, 'cards', (raw) => (raw === 'cards' || raw === 'table' ? raw : undefined))

/** How the Profiles page and the Formats page show their items: cards, as Sonarr and Radarr do, or a table. */
export const RULE_PAGE_VIEW = { profiles: ruleView('kow.admin.profiles.view'), formats: ruleView('kow.admin.formats.view') } as const

