/* The Downloader: the live state of kownip's built-in download engines (`GET /api/v1/admin/downloader`), its pause and
   its settings. The types are the spec's; the calls are the typed `api`. */
import { useMemo } from 'react'
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { POLL, api, type components } from '@kow/shared'
import { kindInfo, useClients, type DownloadClient } from './downloadClients'

type S = components['schemas']
export type DownloaderSnapshot = S['DownloaderSnapshot']
export type UsenetSnapshot = S['UsenetSnapshot']
export type UsenetServer = S['UsenetServer']
export type UsenetJob = S['UsenetJob']
export type UsenetJobState = UsenetJob['state']
export type DownloaderWarning = S['DownloaderWarning']
export type TorrentSnapshot = S['TorrentSnapshot']
export type TorrentJob = S['TorrentJob']
export type TorrentState = TorrentJob['state']
export type DownloaderPause = S['DownloaderPause']

/** The settings as the API answers them: every field is there. The spec marks them all optional because a body may leave
    one out (it then takes its default), and a body from the page always holds the whole object. */
export type DownloaderSettings = Required<Omit<S['DownloaderSettings'], 'speed_limit_bytes_per_second' | 'fast_start' | 'prefetch'>> & {
  speed_limit_bytes_per_second: number | null
  fast_start: Required<S['FastStartSettings']>
  prefetch: Required<S['PrefetchSettings']>
}

/** The smallest speed limit the API takes (100 KiB/s). */
export const MIN_SPEED_LIMIT = 102_400

const downloaderKey = ['downloader'] as const
const settingsKey = [...downloaderKey, 'settings'] as const

/** The snapshot of the engines, asked again every 2 seconds while the page is open. A hidden tab does not ask (the
    query client's default). `enabled` is false while no built-in client is on. The last answer stays on screen while the
    next one is on its way, so a number never blinks out. */
export const useDownloaderSnapshot = (enabled = true) =>
  useQuery({
    queryKey: downloaderKey,
    queryFn: () => api.get('/api/v1/admin/downloader'),
    enabled,
    refetchInterval: POLL.live,
    placeholderData: keepPreviousData,
  })

/** The settings, as the API holds them. Spec gap: the answer has every field of `DownloaderSettings`, `fast_start` and
    `prefetch` included, though the spec marks them optional. */
const asFull = (settings: S['DownloaderSettings']) => settings as DownloaderSettings
const readSettings = async () => asFull(await api.get('/api/v1/admin/downloader/settings'))

/** Pause the downloads for `minutes` (1 to 1440), or until someone resumes them (`null`). */
export const useSetPause = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (minutes: number | null) => api.put('/api/v1/admin/downloader/pause', { body: { minutes } }),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: downloaderKey }),
  })
}

export const useResume = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: () => api.delete('/api/v1/admin/downloader/pause'),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: downloaderKey }),
  })
}

/** The settings, for the screens that edit them. */
export const useDownloaderSettings = () => useQuery({ queryKey: settingsKey, queryFn: readSettings })

/** Change some of the settings. `PUT` takes the whole object and fills what it misses with defaults, so this reads the
    settings first and sends them back with `part` laid over them: a section never undoes another's save. */
export const useChangeSettings = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: async (part: Partial<DownloaderSettings>) => {
      const current = await readSettings()
      return asFull(await api.put('/api/v1/admin/downloader/settings', { body: { ...current, ...part } }))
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
