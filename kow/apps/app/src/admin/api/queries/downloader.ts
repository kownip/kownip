/* The Downloader: the live state of kownip's built-in download engines (`GET /api/v1/admin/downloader`), its pause and
   its settings. The types below mirror the API contract in `docs/downloader.md`. They are replaced by the generated types
   (`components['schemas']`) and the typed `api` calls when the spec lands. */
import { useMemo } from 'react'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { POLL, requestWithStatus } from '@kow/shared'
import { kindInfo, useClients, type DownloadClient } from './downloadClients'

export interface DownloaderWarning {
  at: string
  level: 'warning' | 'error'
  server: string | null
  job: string | null
  text: string
  /** The same text within 60 s is folded into one entry. */
  repeats: number
}

export interface UsenetServer {
  /** Opaque, stable for a host:port:username. */
  key: string
  /** The built-in clients that use it. */
  client_ids: string[]
  name: string
  host: string
  port: number
  tls: boolean
  username: string
  priority: number
  backup: boolean
  state: 'connected' | 'connecting' | 'idle' | 'error' | 'disabled'
  connections: { open: number; busy: number; connecting: number; limit: number }
  rate_bytes_per_second: number
  /** Since the server started. */
  articles: { ok: number; missing: number; failed: number }
  /** Since the server started. */
  bytes: number
  /** The last connect or sign-in error, in plain words. */
  error: string | null
  error_at: string | null
}

export type UsenetJobState = 'waiting' | 'checking' | 'downloading' | 'completed' | 'failed'

export interface UsenetJob {
  /** The job id, equal to the grab's `client_item_id`. */
  id: string
  client_id: string | null
  grab_id: string | null
  name: string
  category: string
  /** `waiting` is a paused job or one that waits for its server. */
  state: UsenetJobState
  /** The check step, as `DownloadLive.step`. */
  step: string | null
  step_percent: number | null
  total_bytes: number | null
  remaining_bytes: number | null
  rate_bytes_per_second: number | null
  eta_seconds: number | null
  articles: { done: number; missing: number }
  message: string | null
  added_at: string
  finished_at: string | null
}

export interface UsenetSnapshot {
  paused: boolean
  /** Set when paused for a duration. */
  resume_at: string | null
  speed_limit_bytes_per_second: number | null
  /** All downloads, now (5 s window). */
  rate_bytes_per_second: number
  /** Bytes per second, one value per second, oldest first, the last 300 s. */
  rate_history: number[]
  /** Downloads not finished. */
  remaining_bytes: number
  eta_seconds: number | null
  /** The engine's folder, a path inside the server. */
  working_folder: string
  free_bytes: number | null
  activity: { streams: number; downloads: number }
  cache: { used_bytes: number; capacity_bytes: number; hits: number; misses: number }
  /** In priority order. */
  servers: UsenetServer[]
  /** Active first, then the most recent finished (at most 50). */
  jobs: UsenetJob[]
  /** Newest first, at most 100. */
  warnings: DownloaderWarning[]
}

export type TorrentState = 'checking' | 'downloading' | 'seeding' | 'paused' | 'completed' | 'failed'

export interface TorrentJob {
  /** The info hash, equal to the grab's `client_item_id`. */
  id: string
  client_id: string | null
  grab_id: string | null
  name: string
  state: TorrentState
  progress_percent: number
  total_bytes: number | null
  done_bytes: number | null
  rate_bytes_per_second: number
  upload_bytes_per_second: number
  peers: number
  ratio: number | null
  eta_seconds: number | null
  message: string | null
}

export interface TorrentSnapshot {
  rate_bytes_per_second: number
  upload_bytes_per_second: number
  torrents: TorrentJob[]
}

export interface DownloaderSnapshot {
  /** Null when no built-in Usenet client is enabled. */
  usenet: UsenetSnapshot | null
  /** Null when no built-in torrent client is enabled. */
  torrent: TorrentSnapshot | null
}

/** The settings the page changes by themselves. The rest of the object goes back as it was read. */
export interface DownloaderSettings {
  /** At least 102400 when set. */
  speed_limit_bytes_per_second: number | null
  verify: 'header' | 'full'
  repair: 'on' | 'off'
  on_unhealthy: 'research' | 'remove' | 'nothing'
  fast_start: Record<string, unknown>
  prefetch: Record<string, unknown>
}

export interface DownloaderPause { paused: boolean; resume_at: string | null }

/** The smallest speed limit the API takes (100 KiB/s). */
export const MIN_SPEED_LIMIT = 102_400

const downloaderKey = ['downloader'] as const
const settingsKey = [...downloaderKey, 'settings'] as const

const PATH = '/api/v1/admin/downloader'

/** The snapshot of the engines, asked again every 2 seconds while the page is open. A hidden tab does not ask (the
    query client's default). `enabled` is false while no built-in client is on. The last answer stays on screen while the
    next one is on its way, so a number never blinks out. */
export const useDownloaderSnapshot = (enabled = true) =>
  useQuery({
    queryKey: downloaderKey,
    queryFn: async () => (await requestWithStatus<DownloaderSnapshot>(PATH)).data,
    enabled,
    refetchInterval: POLL.live,
    placeholderData: keepPreviousData,
  })

/** The settings, as the API holds them. */
const readSettings = async () => (await requestWithStatus<DownloaderSettings>(`${PATH}/settings`)).data

/** Pause the downloads for `minutes` (1 to 1440), or until someone resumes them (`null`). */
export const useSetPause = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: async (minutes: number | null) => (await requestWithStatus<DownloaderPause>(`${PATH}/pause`, { method: 'PUT', body: { minutes } })).data,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: downloaderKey }),
  })
}

export const useResume = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: async () => (await requestWithStatus<DownloaderPause>(`${PATH}/pause`, { method: 'DELETE' })).data,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: downloaderKey }),
  })
}

/** The settings, for the screens that edit them. */
export const useDownloaderSettings = () => useQuery({ queryKey: settingsKey, queryFn: readSettings })

/** Save the whole settings object (`PUT` takes the full object). */
export const useSaveDownloaderSettings = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: async (settings: DownloaderSettings) => (await requestWithStatus<DownloaderSettings>(`${PATH}/settings`, { method: 'PUT', body: settings })).data,
    onSuccess: (saved) => {
      queryClient.setQueryData(settingsKey, saved)
      return queryClient.invalidateQueries({ queryKey: downloaderKey })
    },
  })
}

/** Set the speed limit (`null`: none). It reads the settings first, so the other fields go back as they are. */
export const useSetSpeedLimit = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: async (limit: number | null) => {
      const current = await readSettings()
      return (await requestWithStatus<DownloaderSettings>(`${PATH}/settings`, { method: 'PUT', body: { ...current, speed_limit_bytes_per_second: limit } })).data
    },
    onSuccess: (saved) => {
      queryClient.setQueryData(settingsKey, saved)
      return queryClient.invalidateQueries({ queryKey: downloaderKey })
    },
  })
}

/** At least one enabled client is one of kownip's own engines. */
export const hasBuiltinClient = (clients: readonly DownloadClient[] | undefined) => !!clients?.some((client) => client.enabled && kindInfo(client.kind).builtin)

/** Whether a built-in client is on, from the clients list (`pending` while it is not read yet; `enabled` false asks nothing). The Downloader page and
    its place in the menus show only while one is. */
export function useBuiltinClientOn(enabled = true) {
  const clients = useClients(enabled)
  return { pending: clients.isPending, on: hasBuiltinClient(clients.data?.items) }
}

/** The ids of the enabled built-in clients: a download of one of them has a page in the Downloader. */
export function useBuiltinClientIds(): ReadonlySet<string> {
  const clients = useClients()
  return useMemo(() => new Set((clients.data?.items ?? []).filter((c) => c.enabled && kindInfo(c.kind).builtin).map((c) => c.id)), [clients.data])
}
