import { localStorageTablePrefs } from '../../components/tablePrefs'
import { ADMIN_TABLES } from '../../storageKeys'

export const SEARCH_TABLE = localStorageTablePrefs(ADMIN_TABLES.acquisitionSearch)

export const QUEUE_TABLE = localStorageTablePrefs(ADMIN_TABLES.downloadQueue)

export const HISTORY_TABLE = localStorageTablePrefs(ADMIN_TABLES.downloadHistory)

export const BLOCKED_TABLE = localStorageTablePrefs(ADMIN_TABLES.acquisitionBlocklist)

export const DOWNLOADER_TABLE = localStorageTablePrefs(ADMIN_TABLES.downloaderQueue)

export const DOWNLOADER_TORRENTS_TABLE = localStorageTablePrefs(ADMIN_TABLES.downloaderTorrents)

export const DOWNLOADER_STREAMS_TABLE = localStorageTablePrefs(ADMIN_TABLES.downloaderStreams)
