// A title's downloads and requests, for the title page: what moss is fetching for each episode (or the film), the
// actions on it, and the pure mapping from the server's list to one episode's status. The components are in
// AcquisitionStatus.tsx.
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react'
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { ApiError, request, useAuth, useErrorToast, useToast, type components } from '@kow/shared'
import { isDemo } from './demo'

type Schemas = components['schemas']
/** What the download client says about a grab now. */
export type DownloadLive = Schemas['DownloadLive']
export type TitleAcquisitionRequest = Schemas['TitleAcquisitionRequest']
export type TitleAcquisitionGrab = Schemas['TitleAcquisitionGrab']
/** One request or grab: a whole season or film when `episodes` is empty, else those episodes of the season. */
export type TitleAcquisition = Schemas['TitleAcquisition']
export interface TitleAcquisitionList { items: TitleAcquisition[] }

const at = (id: string) => encodeURIComponent(id)
const ADMIN = '/api/v1/admin'

export const acquisitionKey = (titleId: string) => ['title-acquisition', titleId] as const
/** Every title's key, for an action that does not know which title it changed (a grab from Manual Search). */
export const ACQUISITION_KEY = ['title-acquisition'] as const

/** How often the list is read while something is on the way. Tests make it short. */
export const acquisitionTiming = { pollMs: 5000 }

export const loadTitleAcquisition = (titleId: string) => request<TitleAcquisitionList>(`/api/v1/titles/${at(titleId)}/acquisition`)

/** Read again every few seconds while anything is on the way; stop when nothing is. */
export const pollInterval = (data: TitleAcquisitionList | undefined): number | false => (data && data.items.length > 0 ? acquisitionTiming.pollMs : false)

/** The title's downloads and requests. Off for an invented title and when nobody is signed in. */
export function useTitleAcquisition(titleId: string | undefined) {
  const { state } = useAuth()
  const on = !!titleId && !isDemo(titleId) && state.status === 'signedIn'
  return useQuery({
    queryKey: acquisitionKey(titleId ?? ''),
    queryFn: () => loadTitleAcquisition(titleId!),
    enabled: on,
    retry: false,
    refetchOnWindowFocus: true,
    refetchInterval: (query) => pollInterval(query.state.data),
  })
}

/** After an action that can start or end a download somewhere. */
export const refreshAcquisition = (client: QueryClient) => client.invalidateQueries({ queryKey: ACQUISITION_KEY })

/* ---- one episode's status ---- */

export type ActivityKind = 'downloading' | 'paused' | 'stalled' | 'failed' | 'import_failed' | 'importing' | 'queued' | 'searching' | 'requested'

export interface EpisodeActivity {
  kind: ActivityKind
  item: TitleAcquisition
  grab: TitleAcquisitionGrab | null
  request: TitleAcquisitionRequest | null
  /** 0 to 1, when the client knows the size and what is left. */
  progress?: number
  totalBytes?: number
  downloadedBytes?: number
  etaSeconds?: number
  /** Bytes a second, from what is left and the time left. */
  speed?: number
  /** The client's note (stalled, failed) or its error (queued). */
  message?: string
  /** The episode is in the library and this grab replaces its file. */
  upgrading: boolean
}

const matches = (item: TitleAcquisition, season: number | null, number: number | null) =>
  item.season === season && (item.episodes.length === 0 || number === null || item.episodes.includes(number))

/** What moss is doing for one episode (season and number) or the film (both null), or null when nothing. An owned
    episode only has a status while a grab replaces its file. */
export function episodeActivity(items: readonly TitleAcquisition[], season: number | null, number: number | null, owned: boolean): EpisodeActivity | null {
  const hits = items.filter((item) => matches(item, season, number))
  const item = hits.find((i) => i.grab) ?? hits[0]
  if (!item) return null
  const { grab, request: req } = item
  if (owned && !grab) return null
  const base = { item, grab, request: req, upgrading: owned && !!grab }
  if (!grab) {
    if (!req) return null
    return { ...base, kind: req.state === 'pending' ? 'requested' : req.state === 'wanted' ? 'searching' : 'queued' }
  }
  const live = grab.live
  const total = live?.total_bytes ?? undefined
  const remaining = live?.remaining_bytes ?? undefined
  const sized = total !== undefined && total > 0 && remaining !== undefined
  const progress = sized ? Math.min(1, Math.max(0, 1 - remaining / total)) : undefined
  const eta = live?.eta_seconds ?? undefined
  const numbers = {
    progress,
    totalBytes: total,
    downloadedBytes: sized ? Math.max(0, total - remaining) : undefined,
    etaSeconds: eta ?? undefined,
    speed: remaining !== undefined && remaining > 0 && eta !== undefined && eta > 0 ? remaining / eta : undefined,
  }
  if (grab.state === 'import_failed') return { ...base, kind: 'import_failed', message: grab.message ?? undefined }
  if (grab.state === 'completed' || live?.status === 'completed') return { ...base, kind: 'importing' }
  switch (live?.status) {
    case 'paused': return { ...base, ...numbers, kind: 'paused' }
    case 'warning': return { ...base, ...numbers, kind: 'stalled', message: live.message ?? undefined }
    case 'failed': return { ...base, ...numbers, kind: 'failed', message: live.message ?? grab.message ?? undefined }
    case 'downloading': return { ...base, ...numbers, kind: 'downloading' }
    default: return { ...base, ...numbers, kind: 'queued', message: grab.client_error ?? undefined }
  }
}

/** Kinds that show how far the download is. */
export const hasProgress = (a: EpisodeActivity) => a.progress !== undefined && (a.kind === 'downloading' || a.kind === 'paused' || a.kind === 'stalled')

/* ---- words ---- */

const UNITS = ['B', 'KB', 'MB', 'GB', 'TB']
/** "590 MB", "3.4 MB", "1.4 GB". */
export function bytes(n: number): string {
  let v = n
  let u = 0
  while (v >= 1000 && u < UNITS.length - 1) { v /= 1000; u++ }
  const decimal = (u >= 3 && v < 100) || (u === 2 && v < 10)
  return `${decimal ? v.toFixed(1) : Math.round(v)} ${UNITS[u]}`
}
/** "4 min", "1 h 5 min", "under 1 min". */
export function duration(seconds: number): string {
  const min = Math.round(seconds / 60)
  if (min < 1) return 'under 1 min'
  if (min < 60) return `${min} min`
  const h = Math.floor(min / 60)
  const rest = min % 60
  return rest ? `${h} h ${rest} min` : `${h} h`
}
/** "just now", "12 min ago", "2 h ago", "3 d ago". */
export function ago(iso: string, now = Date.now()): string {
  const s = (now - new Date(iso).getTime()) / 1000
  if (!Number.isFinite(s) || s < 60) return 'just now'
  if (s < 3600) return `${Math.floor(s / 60)} min ago`
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`
  return `${Math.floor(s / 86400)} d ago`
}
export const percent = (p: number) => `${Math.floor(p * 100)}%`

/** "Downloading 42%", "Paused · 42%", "Searching"… the status in a few words. */
export function activityLabel(a: EpisodeActivity): string {
  const pc = a.progress !== undefined ? percent(a.progress) : ''
  switch (a.kind) {
    case 'downloading': return `${a.upgrading ? 'Upgrading' : 'Downloading'}${pc ? ` ${pc}` : ''}`
    case 'paused': return pc ? `Paused · ${pc}` : 'Paused'
    case 'stalled': return pc ? `Stalled · ${pc}` : 'Stalled'
    case 'failed': return 'Download failed'
    case 'import_failed': return 'Import failed'
    case 'importing': return 'Importing'
    case 'queued': return a.upgrading ? 'Upgrade queued' : 'Queued'
    case 'searching': return 'Searching'
    case 'requested': return 'Requested'
  }
}

/** "by you · 12 min ago", "by Sam · 2 h ago", or "Automatic search" when nobody asked. */
export function requestedLine(a: EpisodeActivity, now = Date.now()): string {
  const r = a.request
  if (!r) return 'Automatic search'
  return `by ${r.mine ? 'you' : r.requested_by ?? 'someone'} · ${ago(r.created_at, now)}`
}

/** "590 MB of 1.4 GB", or the size alone. */
export function downloadedLine(a: EpisodeActivity): string {
  if (a.downloadedBytes !== undefined && a.totalBytes !== undefined) return `${bytes(a.downloadedBytes)} of ${bytes(a.totalBytes)}`
  const size = a.totalBytes ?? a.grab?.size ?? undefined
  return size ? bytes(size) : '—'
}

export const speedLine = (a: EpisodeActivity) => (a.speed !== undefined ? `${bytes(a.speed)}/s` : '—')
export const etaLine = (a: EpisodeActivity) => (a.etaSeconds !== undefined && a.etaSeconds > 0 ? `${duration(a.etaSeconds)} left` : '')

/** The three lines of a row's status lane: the label, the faint text at the right, and the faint line under the bar. */
export function laneText(a: EpisodeActivity, now = Date.now()): { label: string; side: string; sub: string } {
  const label = activityLabel(a)
  switch (a.kind) {
    case 'downloading': return { label, side: etaLine(a), sub: [downloadedLine(a), a.speed !== undefined ? speedLine(a) : ''].filter(Boolean).join(' · ') }
    case 'paused': return { label, side: '', sub: downloadedLine(a) }
    case 'stalled': return { label, side: '', sub: a.message ?? 'The download does not move' }
    case 'failed': return { label, side: '', sub: a.message ?? 'The client stopped the download' }
    case 'import_failed': return { label, side: '', sub: a.message ?? 'The download could not be imported' }
    case 'importing': return { label, side: '', sub: 'Adding to the library' }
    case 'queued': return { label, side: '', sub: a.message ?? (a.grab ? `Waiting in ${a.grab.client_name}` : 'Waiting for the client') }
    case 'searching': return { label, side: a.request?.searched_at ? `Last search ${ago(a.request.searched_at, now)}` : '', sub: `Requested ${requestedLine(a, now)}` }
    case 'requested': return { label, side: '', sub: a.request?.mine ? 'Waiting for approval' : `Requested by ${a.request?.requested_by ?? 'someone'}` }
  }
}

/** "This episode", "Season 1", "3 episodes", "This movie". */
export function scopeLine(item: TitleAcquisition): string {
  if (item.season === null) return 'This movie'
  if (item.episodes.length === 0) return item.season === 0 ? 'Specials' : `Season ${item.season}`
  return item.episodes.length === 1 ? 'This episode' : `${item.episodes.length} episodes`
}

/* ---- actions ---- */

/** The actions on a request or a download. Each one reads the list again when it ends, and says why in a toast when
    it fails. */
export function useAcquisitionActions(titleId: string) {
  const client = useQueryClient()
  const toast = useToast()
  const showError = useErrorToast()
  const run = useCallback(async (call: () => Promise<unknown>, failure: string, done?: string) => {
    try {
      await call()
      if (done) toast(done)
      return true
    } catch (err) {
      if (err instanceof ApiError && err.code === 'pause_unsupported') toast('This download client cannot pause.')
      else showError(err, failure)
      return false
    } finally {
      void refreshAcquisition(client)
    }
  }, [client, toast, showError])

  /** Show the new state at once, before moss answers. */
  const setLive = useCallback((grabId: string, status: DownloadLive['status']) => {
    client.setQueryData<TitleAcquisitionList>(acquisitionKey(titleId), (old) => old && {
      items: old.items.map((item) => (item.grab?.id === grabId
        ? { ...item, grab: { ...item.grab, live: { total_bytes: null, remaining_bytes: null, eta_seconds: null, message: null, seeding: false, ...item.grab.live, status } } }
        : item)),
    })
  }, [client, titleId])

  return {
    pause: (grabId: string) => { setLive(grabId, 'paused'); return run(() => request(`${ADMIN}/grabs/${at(grabId)}/pause`, { method: 'POST' }), "Couldn't pause the download") },
    resume: (grabId: string) => { setLive(grabId, 'downloading'); return run(() => request(`${ADMIN}/grabs/${at(grabId)}/resume`, { method: 'POST' }), "Couldn't resume the download") },
    /** Block this release and let moss search for another one. */
    retry: (grabId: string) => {
      markCanceled(grabId)
      return run(() => request(`${ADMIN}/grabs/${at(grabId)}?blocklist=true`, { method: 'DELETE' }), "Couldn't remove the release", 'Searching for another release…')
    },
    /** Try again to import a finished download that moss could not import. */
    retryImport: (grabId: string) => run(() => request(`${ADMIN}/grabs/${at(grabId)}/import`, { method: 'POST' }), "Couldn't retry the import", 'Trying the import again…'),
    /** Stop the download, and the request it was for, so moss does not search again. */
    cancelDownload: (grabId: string, requestId?: string) => {
      markCanceled(grabId)
      return run(async () => {
        await request(`${ADMIN}/grabs/${at(grabId)}`, { method: 'DELETE' })
        if (requestId) await request(`/api/v1/requests/${at(requestId)}`, { method: 'DELETE' })
      }, "Couldn't cancel the download", 'Download canceled')
    },
    cancelRequest: (requestId: string, done = 'Request canceled') => run(() => request(`/api/v1/requests/${at(requestId)}`, { method: 'DELETE' }), "Couldn't cancel the request", done),
    approve: (requestId: string) => run(() => request(`${ADMIN}/requests/${at(requestId)}/approve`, { method: 'POST' }), "Couldn't approve the request", 'Request approved'),
    decline: (requestId: string) => run(() => request(`${ADMIN}/requests/${at(requestId)}/decline`, { method: 'POST' }), "Couldn't decline the request", 'Request declined'),
    searchNow: (requestId: string) => run(() => request(`${ADMIN}/requests/${at(requestId)}/search`, { method: 'POST' }), "Couldn't start the search", 'Searching…'),
  }
}
export type AcquisitionActions = ReturnType<typeof useAcquisitionActions>

/* ---- imports: a grab that ends ---- */

/** Grabs canceled from this page: their end is not an import. */
const canceled = new Set<string>()
const markCanceled = (grabId: string) => canceled.add(grabId)

/** Episodes added to the library while this page was open ("season-number"), per title, for this session. */
const added = new Map<string, Set<string>>()
const addedKey = (season: number | null, number: number | null) => `${season ?? 'film'}-${number ?? 'all'}`

/** Tests only. */
export function resetImports() { canceled.clear(); added.clear() }

/** Watches the list for grabs that end. When one goes (moss imported the file), the episode list, the watch progress
    and Continue watching are read again, so the row turns into a playable one. Returns whether an episode was added
    in this session ("Added just now"). */
export function useImportRefresh(titleId: string, data: TitleAcquisitionList | undefined) {
  const client = useQueryClient()
  const seen = useRef(new Map<string, TitleAcquisition>())
  const [, bump] = useState(0)
  useEffect(() => {
    if (!data) return
    const now = new Map<string, TitleAcquisition>()
    for (const item of data.items) if (item.grab) now.set(item.grab.id, item)
    const gone = [...seen.current].filter(([id]) => !now.has(id))
    seen.current = now
    if (!gone.length) return
    const imported = gone.filter(([id]) => !canceled.has(id))
    if (imported.length) {
      const set = added.get(titleId) ?? new Set<string>()
      for (const [, item] of imported) {
        if (item.episodes.length === 0) set.add(addedKey(item.season, null))
        for (const n of item.episodes) set.add(addedKey(item.season, n))
      }
      added.set(titleId, set)
      bump((n) => n + 1)
    }
    void client.invalidateQueries({ queryKey: ['series-episodes', titleId] })
    void client.invalidateQueries({ queryKey: ['series-progress', titleId] })
    void client.invalidateQueries({ queryKey: ['continue-watching', titleId] })
    void client.invalidateQueries({ queryKey: ['title', titleId] })
  }, [client, data, titleId])
  return useCallback((season: number | null, number: number | null) => {
    const set = added.get(titleId)
    return !!set && (set.has(addedKey(season, number)) || set.has(addedKey(season, null)))
  }, [titleId])
}

/* ---- the Download overview setting, per user on this device ---- */

const overviewKey = (userId: string) => `kownip.title.overview.${userId}`
const overviewListeners = new Set<() => void>()
const subscribeOverview = (l: () => void) => { overviewListeners.add(l); return () => { overviewListeners.delete(l) } }
const readOverview = (userId: string | undefined) => {
  if (!userId) return false
  try { return localStorage.getItem(overviewKey(userId)) === 'on' } catch { return false }
}

export function setOverviewShown(userId: string, on: boolean): void {
  try {
    if (on) localStorage.setItem(overviewKey(userId), 'on')
    else localStorage.removeItem(overviewKey(userId))
  } catch { /* storage blocked: nothing is kept */ }
  for (const l of overviewListeners) l()
}

/** Whether the signed-in user shows the Download overview strip, and the switch. Off when nobody is signed in. */
export function useOverviewSetting(): { userId?: string; shown: boolean; setShown: (on: boolean) => void } {
  const { state } = useAuth()
  const userId = state.status === 'signedIn' ? state.user.id : undefined
  const shown = useSyncExternalStore(subscribeOverview, () => readOverview(userId))
  const setShown = useCallback((on: boolean) => { if (userId) setOverviewShown(userId, on) }, [userId])
  return { userId, shown, setShown }
}
