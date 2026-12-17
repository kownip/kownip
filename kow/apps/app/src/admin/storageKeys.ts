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
  acquisitionSearch: 'kow.admin.acquisition.search.table',
  downloadQueue: 'kow.admin.download.queue.table',
  downloadHistory: 'kow.admin.download.history.table',
  downloaderQueue: 'kow.admin.downloader.queue.table',
  downloaderTorrents: 'kow.admin.downloader.torrents.table',
  downloaderStreams: 'kow.admin.downloader.streams.table',
  acquisitionBlocklist: 'kow.admin.acquisition.blocklist.table',
  requestsWaiting: 'kow.admin.requests.waiting.table',
  requestsAll: 'kow.admin.requests.all.table',
} as const

