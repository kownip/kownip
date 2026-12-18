/* kownip's own downloaders: each built-in client (`usenet`, `torrent`) is one, with its own live state, pause and
   settings. The brief state of all of them (`GET /admin/downloaders`) feeds the Clients list; the full state of one
   (`GET /admin/download-clients/{id}/live`) feeds its page. The types are the spec's; the calls are the typed `api`. */
import { useMemo } from 'react'
import { keepPreviousData, skipToken, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { POLL, api, type components } from '@kow/shared'
import { acquisitionKeys } from './acquisitionKeys'
import { useClients, type DownloadClient, type DownloadClientInput } from './downloadClients'

type S = components['schemas']
export type DownloaderSummary = S['DownloaderSummary']
export type DownloaderLive = S['DownloaderLive']
export type UsenetSnapshot = S['UsenetSnapshot']
export type UsenetAccountState = S['UsenetAccountState']
export type UsenetJob = S['UsenetJob']
export type UsenetStream = S['UsenetStream']
export type UsenetJobState = UsenetJob['state']
export type DownloaderWarning = S['DownloaderWarning']
export type TorrentSnapshot = S['TorrentSnapshot']
export type TorrentJob = S['TorrentJob']
export type TorrentState = TorrentJob['state']
export type DownloadClientAccount = S['DownloadClientAccount']
export type DownloadClientAccountInput = S['DownloadClientAccountInput']

/** What a downloader does with a grab: downloads it to disk, or adds its files to the library and fetches them as
    they play. Set when the downloader is made; it never changes. */
export type DownloaderMode = NonNullable<DownloadClient['mode']>
/** A built-in client: one of kownip's own downloaders. */
export type Downloader = DownloadClient & { kind: 'usenet' | 'torrent' }

export const isDownloader = (client: DownloadClient): client is Downloader => client.kind === 'usenet' || client.kind === 'torrent'

/** The mode of a downloader; `download` when the answer leaves it out. */
export const modeOf = (client: Pick<DownloadClient, 'mode'>): DownloaderMode => client.mode ?? 'download'

/** The smallest speed limit the API takes (100 KiB/s). */
export const MIN_SPEED_LIMIT = 102_400

const liveKey = (id: string) => [...acquisitionKeys.downloaders, 'live', id]

/** The brief state of every downloader, asked again every 2 seconds while the list is on screen. A hidden tab does not
    ask (the query client's default). */
export const useDownloaders = (enabled = true) =>
  useQuery({
    queryKey: acquisitionKeys.downloaders,
    queryFn: () => api.get('/api/v1/admin/downloaders'),
    enabled,
    refetchInterval: POLL.live,
    placeholderData: keepPreviousData,
  })

/** What one downloader is doing now, asked again every 2 seconds while its page is open. The last answer stays on
    screen while the next one is on its way, so a number never blinks out. */
export const useDownloaderLive = (id: string | undefined) =>
  useQuery({
    queryKey: liveKey(id ?? ''),
    queryFn: id ? () => api.get('/api/v1/admin/download-clients/{id}/live', { path: { id } }) : skipToken,
    refetchInterval: POLL.live,
    placeholderData: keepPreviousData,
  })

const useRefreshDownloader = () => {
  const queryClient = useQueryClient()
  return () => queryClient.invalidateQueries({ queryKey: acquisitionKeys.downloaders })
}

/** Pause one downloader for `minutes` (1 to 1440), or until someone resumes it (`null`). */
export const useSetPause = (id: string) => {
  const refresh = useRefreshDownloader()
  return useMutation({
    mutationFn: (minutes: number | null) => api.put('/api/v1/admin/download-clients/{id}/pause', { path: { id }, body: { minutes } }),
    onSuccess: refresh,
  })
}

export const useResume = (id: string) => {
  const refresh = useRefreshDownloader()
  return useMutation({
    mutationFn: () => api.delete('/api/v1/admin/download-clients/{id}/pause', { path: { id } }),
    onSuccess: refresh,
  })
}

/** Remove a job of one downloader that another app added (`outside`). */
export const useRemoveJob = (id: string) => {
  const refresh = useRefreshDownloader()
  return useMutation({
    mutationFn: (job: string) => api.delete('/api/v1/admin/download-clients/{id}/jobs/{job}', { path: { id, job } }),
    onSuccess: refresh,
  })
}

/** The ids of the built-in clients: a download of one of them has a place on that downloader's page. */
export function useDownloaderIds(): ReadonlySet<string> {
  const clients = useClients()
  return useMemo(() => new Set((clients.data?.items ?? []).filter(isDownloader).map((c) => c.id)), [clients.data])
}

/** The accounts of a saved downloader as the input that keeps them: each by its id, so its stored password stays. */
export const accountInputs = (client: Pick<DownloadClient, 'accounts' | 'mode'>): DownloadClientAccountInput[] =>
  (client.accounts ?? []).map((a) => ({
    id: a.id, name: a.name, host: a.host, port: a.port, use_tls: a.use_tls, username: a.username,
    connections: a.connections, priority: a.priority, enabled: a.enabled,
    ...(modeOf(client) === 'on_demand' && a.idle_connections != null ? { idle_connections: a.idle_connections } : {}),
  }))

/** A saved downloader as the input that saves it again unchanged. Only the fields of its kind and mode go back: the
    API refuses the others. The answer carries a field exactly when it belongs to the mode, so that is the test. */
export function downloaderInput(client: Downloader): DownloadClientInput {
  const usenet = client.kind === 'usenet'
  return {
    name: client.name,
    kind: client.kind,
    mode: modeOf(client),
    category: client.category,
    priority: client.priority,
    enabled: client.enabled,
    remove_completed: client.remove_completed,
    remove_failed: client.remove_failed,
    on_import_failure: client.on_import_failure,
    redownload_failed: client.redownload_failed,
    tags: client.tags,
    ...(usenet ? { accounts: accountInputs(client) } : {}),
    ...(client.speed_limit_bytes_per_second !== undefined ? { speed_limit_bytes_per_second: client.speed_limit_bytes_per_second } : {}),
    ...(usenet && client.verify ? { verify: client.verify } : {}),
    ...(client.active_jobs ? { active_jobs: client.active_jobs } : {}),
    ...(client.repair ? { repair: client.repair } : {}),
    ...(client.on_unhealthy ? { on_unhealthy: client.on_unhealthy } : {}),
    ...(!usenet && client.seed_ratio != null ? { seed_ratio: client.seed_ratio } : {}),
    ...(!usenet && client.seed_minutes != null ? { seed_minutes: client.seed_minutes } : {}),
  }
}
