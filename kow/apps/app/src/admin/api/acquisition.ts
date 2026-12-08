/* Indexers, download clients, remote path mappings, release search, grabs, the blocklist and requests
   (moss `docs/downloaders.md`). Types come from the pinned spec. */
import { useInfiniteQuery, useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { downloadsChanged, expectingDownloads, markOld, titleFilesChanged } from '../../changed'
import { POLL, pollWhile, request, type components } from '@kow/shared'

type S = components['schemas']
export type Indexer = S['Indexer']
export type IndexerInput = S['IndexerInput']
export type IndexerTestResult = S['IndexerTestResult']
export type IndexerStatus = S['IndexerStatus']
export type DownloadClient = S['DownloadClient']
/** The generator makes a field with a default required. moss refuses `verify`, `on_unhealthy`, `repair` and the fast
    start fields on every kind except `usenet`, so they are optional here. `on_import_failure` and `redownload_failed`
    have a default on every kind, so they are optional too. */
type FastStart = 'fast_start' | 'fast_start_bytes' | 'fast_start_head_bytes' | 'fast_start_tail_bytes' | 'fast_start_max_age_days'
  | 'prefetch_continue' | 'prefetch_next_episode' | 'prefetch_hover' | 'prefetch_title_open' | 'prefetch_connections'
  | 'prefetch_hover_dwell_ms' | 'prefetch_per_minute' | 'idle_connections'
type UsenetOnly = 'verify' | 'on_unhealthy' | 'repair' | FastStart
type Defaulted = UsenetOnly | 'on_import_failure' | 'redownload_failed'
export type DownloadClientInput = Omit<S['DownloadClientInput'], Defaulted> & Partial<Pick<S['DownloadClientInput'], Defaulted>>
export type DownloadClientTestResult = S['DownloadClientTestResult']
export type DownloadItem = S['DownloadItem']
export type RemotePathMapping = S['RemotePathMapping']
export type RemotePathMappingInput = S['RemotePathMappingInput']
export type ReleaseSearchInput = S['ReleaseSearchInput']
export type ReleaseSearchResult = S['ReleaseSearchResult']
export type FoundRelease = S['FoundRelease']
export type Grab = S['Grab']
export type GrabInput = S['GrabInput']
export type BlocklistEntry = S['BlocklistEntry']
export type TitleRequest = S['TitleRequest']
export type QueueEntry = S['QueueEntry']
export type ClientKind = DownloadClient['kind']
export type ClientDependents = S['ClientDependents']
export type FastStartStats = S['FastStartStats']
/** What happens to library files that lose their source when a client is deleted or its provider changes: `keep`
    leaves them (they cannot play until a client has the source again); `redownload` removes them and searches again. */
export type DependentsChoice = components['parameters']['ClientDependents']
export type IndexerKind = Indexer['kind']

const INDEXERS = '/api/v1/admin/indexers'
const CLIENTS = '/api/v1/admin/download-clients'
const MAPPINGS = '/api/v1/admin/remote-path-mappings'
const id = (value: string) => encodeURIComponent(value)

export const listIndexers = () => request<{ items: Indexer[] }>(INDEXERS)
export const saveIndexer = (indexer: IndexerInput, existing?: string) =>
  existing
    ? request<Indexer>(`${INDEXERS}/${id(existing)}`, { method: 'PUT', body: indexer })
    : request<Indexer>(INDEXERS, { method: 'POST', body: indexer })
export const deleteIndexer = (indexer: string) => request<undefined>(`${INDEXERS}/${id(indexer)}`, { method: 'DELETE' })
export const resumeIndexer = (indexer: string) =>
  request<Indexer>(`${INDEXERS}/${id(indexer)}/resume`, { method: 'POST' })
export const testIndexer = (indexer: IndexerInput) =>
  request<IndexerTestResult>('/api/v1/admin/indexer-tests', { method: 'POST', body: indexer })

export const listClients = () => request<{ items: DownloadClient[] }>(CLIENTS)
const dependentsQuery = (choice?: DependentsChoice) => (choice ? `?dependents=${choice}` : '')
export const saveClient = (client: DownloadClientInput, existing?: string, dependents?: DependentsChoice) =>
  existing
    ? request<DownloadClient>(`${CLIENTS}/${id(existing)}${dependentsQuery(dependents)}`, { method: 'PUT', body: client })
    : request<DownloadClient>(CLIENTS, { method: 'POST', body: client })
export const deleteClient = ({ client, dependents }: { client: string; dependents?: DependentsChoice }) =>
  request<undefined>(`${CLIENTS}/${id(client)}${dependentsQuery(dependents)}`, { method: 'DELETE' })
/** The library files, films, episodes and open downloads that lose their source if the client goes or its provider changes. */
export const getClientDependents = (client: string) => request<ClientDependents>(`${CLIENTS}/${id(client)}/dependents`)
export const testClient = (client: DownloadClientInput) =>
  request<DownloadClientTestResult>('/api/v1/admin/download-client-tests', { method: 'POST', body: client })
export const listClientItems = (client: string) => request<{ items: DownloadItem[] }>(`${CLIENTS}/${id(client)}/items`)
/** The fast start store of a built-in Usenet client. Clients of one provider share one store. */
export const getFastStart = (client: string) => request<FastStartStats>(`${CLIENTS}/${id(client)}/fast-start`)
export const clearFastStart = (client: string) => request<undefined>(`${CLIENTS}/${id(client)}/fast-start`, { method: 'DELETE' })

export const listMappings = () => request<{ items: RemotePathMapping[] }>(MAPPINGS)
export const saveMapping = (mapping: RemotePathMappingInput, existing?: string) =>
  existing
    ? request<RemotePathMapping>(`${MAPPINGS}/${id(existing)}`, { method: 'PUT', body: mapping })
    : request<RemotePathMapping>(MAPPINGS, { method: 'POST', body: mapping })
export const deleteMapping = (mapping: string) => request<undefined>(`${MAPPINGS}/${id(mapping)}`, { method: 'DELETE' })

export const searchReleases = (input: ReleaseSearchInput) =>
  request<ReleaseSearchResult>('/api/v1/admin/release-searches', { method: 'POST', body: input })
/** Every grab one request made, in any state, newest first. A request makes a few grabs, so one page holds them. */
export const listRequestGrabs = (requestId: string) =>
  request<{ items: Grab[]; next_cursor: string | null }>(`/api/v1/admin/grabs?request=${encodeURIComponent(requestId)}&limit=500`)
/** One grab, in any state. */
export const getGrab = (grab: string) => request<Grab>(`/api/v1/admin/grabs/${id(grab)}`)
export const createGrab = (grab: GrabInput) => request<Grab>('/api/v1/admin/grabs', { method: 'POST', body: grab })
export const listBlocklist = () => request<{ items: BlocklistEntry[] }>('/api/v1/admin/blocklist')
export const deleteBlocked = (entry: string) =>
  request<undefined>(`/api/v1/admin/blocklist/${id(entry)}`, { method: 'DELETE' })

/** The open downloads, each with what its client says now. */
export const listQueue = () => request<{ items: QueueEntry[] }>('/api/v1/admin/download-queue')
/** The finished downloads, newest first, a page at a time. */
export const HISTORY_STATES = ['imported', 'failed', 'lost', 'removed'] as const
export const listHistory = (cursor?: string) =>
  request<{ items: Grab[]; next_cursor: string | null }>(
    `/api/v1/admin/grabs?state=${HISTORY_STATES.join(',')}&limit=50${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`,
  )
export const removeGrab = (grab: string, blocklist: boolean) =>
  request<undefined>(`/api/v1/admin/grabs/${id(grab)}?blocklist=${blocklist}`, { method: 'DELETE' })
/** Try again to import a download that finished but could not be imported. */
export const retryGrabImport = (grab: string) => request<undefined>(`/api/v1/admin/grabs/${id(grab)}/import`, { method: 'POST' })
/** Pause an open download in its client (`QueueEntry.can_pause`). `live.status` is `paused` after the next poll. */
export const pauseGrab = (grab: string) => request<undefined>(`/api/v1/admin/grabs/${id(grab)}/pause`, { method: 'POST' })
/** Resume a paused download in its client. */
export const resumeGrab = (grab: string) => request<undefined>(`/api/v1/admin/grabs/${id(grab)}/resume`, { method: 'POST' })

/** Every library's default quality profile (libraries with none are left out). */
export const listLibraryProfiles = () =>
  request<{ items: { library_id: string; profile_id: string }[] }>('/api/v1/admin/library-profiles')
export const setLibraryProfile = (library: string, profile: string | null) =>
  profile
    ? request<{ profile_id: string | null }>(`/api/v1/admin/libraries/${id(library)}/quality-profile`, { method: 'PUT', body: { profile_id: profile } })
    : request<undefined>(`/api/v1/admin/libraries/${id(library)}/quality-profile`, { method: 'DELETE' })

export type RequestState = TitleRequest['state']
/** Which requests a list asks for: every user's, in `states` (all states when empty), at most `limit` of them. */
export type RequestFilter = { states?: readonly RequestState[]; limit?: number }
/** `total` counts every match and ignores `limit`. Only `pending` alone lists the oldest first; every other filter
    lists the newest change first. */
export type RequestPage = { items: TitleRequest[]; total: number }
export const listRequests = ({ states, limit }: RequestFilter = {}) => {
  const params = new URLSearchParams({ all: 'true' })
  if (states?.length) params.set('state', states.join(','))
  if (limit) params.set('limit', String(limit))
  return request<RequestPage>(`/api/v1/requests?${params}`)
}
export const getRequest = (request_id: string) => request<TitleRequest>(`/api/v1/requests/${id(request_id)}`)
export type RequestAction = 'approve' | 'decline' | 'search'
/** `reason` goes only with `decline`: moss shows it to the user who asked. */
export const actOnRequest = (request_id: string, action: RequestAction, reason?: string) =>
  request<TitleRequest>(`/api/v1/admin/requests/${id(request_id)}/${action}`, {
    method: 'POST',
    ...(action === 'decline' && reason ? { body: { reason } } : {}),
  })
export const cancelRequest = (request_id: string) =>
  request<TitleRequest>(`/api/v1/requests/${id(request_id)}`, { method: 'DELETE' })

const keys = {
  indexers: ['indexers'],
  clients: ['download-clients'],
  mappings: ['remote-path-mappings'],
  grabs: ['grabs'],
  blocklist: ['blocklist'],
  requests: ['title-requests'],
  downloadQueue: ['download-queue'],
  history: ['download-history'],
  libraryProfiles: ['library-profiles'],
}

export const useIndexers = () => useQuery({ queryKey: keys.indexers, queryFn: listIndexers })
export const useClients = () => useQuery({ queryKey: keys.clients, queryFn: listClients })
export const useMappings = () => useQuery({ queryKey: keys.mappings, queryFn: listMappings })
/** Under the clients key, so a client save reads it again. Off without a client (a client not saved yet). */
const fastStartKey = (client: string | undefined) => [...keys.clients, 'fast-start', client]
export const useFastStart = (client: string | undefined) =>
  useQuery({ queryKey: fastStartKey(client), queryFn: () => getFastStart(client!), enabled: !!client })
/** The client's items, read live from the client; every 10 seconds while one downloads or is checked, else every minute. */
export const useClientItems = (client: string | undefined) =>
  useQuery({
    queryKey: ['client-items', client],
    queryFn: () => listClientItems(client!),
    enabled: !!client,
    refetchInterval: pollWhile<{ items: DownloadItem[] }>((d) => !!d?.items.some((i) => i.status === 'downloading' || i.status === 'checking')),
  })
/** A grab that can still change on its own: moss follows it in the client and imports it. */
const OPEN_GRAB = new Set<Grab['state']>(['grabbed', 'downloading', 'completed', 'importing'])
/** One request's grabs; moss polls the clients every minute, so this follows at half that pace while one is open. */
export const useRequestGrabs = (requestId: string | undefined) =>
  useQuery({
    queryKey: [...keys.grabs, 'request', requestId],
    queryFn: () => listRequestGrabs(requestId!),
    enabled: !!requestId,
    refetchInterval: pollWhile<{ items: Grab[] }>((d) => !!d?.items.some((g) => OPEN_GRAB.has(g.state)), POLL.slow),
  })
/** One grab, read again at the same pace. */
export const useGrabById = (grab: string | undefined) =>
  useQuery({
    queryKey: [...keys.grabs, 'one', grab],
    queryFn: () => getGrab(grab!),
    enabled: !!grab,
    refetchInterval: pollWhile<Grab>((g) => !!g && OPEN_GRAB.has(g.state), POLL.slow),
  })
export const useBlocklist = () => useQuery({ queryKey: keys.blocklist, queryFn: listBlocklist })
/** The queue, read live from the clients. Every 10 seconds while it has an entry or a grab may be on its way (see
    `expectingDownloads`), else every minute. */
export const downloadQueueInterval = pollWhile<{ items: QueueEntry[] }>((d) => !!d?.items.length || expectingDownloads())
export const useDownloadQueue = () => useQuery({ queryKey: keys.downloadQueue, queryFn: listQueue, refetchInterval: downloadQueueInterval })
export const useHistory = () =>
  useInfiniteQuery({
    queryKey: keys.history,
    queryFn: ({ pageParam }) => listHistory(pageParam),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => last.next_cursor ?? undefined,
  })
export const useLibraryProfiles = () => useQuery({ queryKey: keys.libraryProfiles, queryFn: listLibraryProfiles })
/** A request that moves on its own: moss searches for it or downloads it. */
const requestBusy = (r: TitleRequest) => r.searching || r.state === 'grabbed'
/** Requests are polled: a user can ask at any time, and moss moves them on its own as it searches and imports. Every 10
    seconds while one is searching or downloading, else every minute. */
export const useRequests = (filter: RequestFilter = {}) =>
  useQuery({
    queryKey: [...keys.requests, filter.states?.join(',') ?? '', filter.limit ?? 0],
    queryFn: () => listRequests(filter),
    refetchInterval: pollWhile<RequestPage>((d) => !!d?.items.some(requestBusy)),
  })
/** The requests waiting for approval: the Requests page's first section and the rail's badge share this query. */
export const PENDING_REQUESTS: RequestFilter = { states: ['pending'], limit: 12 }
export const useRequest = (requestId: string | undefined) =>
  useQuery({
    queryKey: [...keys.requests, 'one', requestId],
    queryFn: () => getRequest(requestId!),
    enabled: !!requestId,
    refetchInterval: pollWhile<TitleRequest>((r) => !!r && requestBusy(r)),
  })

/** A mutation that refreshes the lists named by `refresh` when it succeeds. `changed` marks what other screens show. */
function useSaving<A, R>(fn: (args: A) => Promise<R>, refresh: string[][], changed?: (client: QueryClient) => void) {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: fn,
    onSuccess: () => {
      changed?.(queryClient)
      return Promise.all(refresh.map((key) => queryClient.invalidateQueries({ queryKey: key })))
    },
  })
}

/** A client that loses its provider can take the source of library files away, and moss can remove and search them again. */
const clientsChanged = (client: QueryClient) => { downloadsChanged(client); titleFilesChanged(client) }

export const useSaveIndexer = () =>
  useSaving(({ indexer, existing }: { indexer: IndexerInput; existing?: string }) => saveIndexer(indexer, existing), [keys.indexers])
export const useDeleteIndexer = () => useSaving(deleteIndexer, [keys.indexers])
export const useTestIndexer = () => useSaving(testIndexer, [keys.indexers])
export const useResumeIndexer = () => useSaving(resumeIndexer, [keys.indexers])
export const useSaveClient = () =>
  useSaving(({ client, existing, dependents }: { client: DownloadClientInput; existing?: string; dependents?: DependentsChoice }) => saveClient(client, existing, dependents), [keys.clients], clientsChanged)
export const useDeleteClient = () => useSaving(deleteClient, [keys.clients], clientsChanged)
export const useClearFastStart = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: clearFastStart,
    // Every client of the provider shows the same store.
    onSuccess: () => queryClient.invalidateQueries({ queryKey: [...keys.clients, 'fast-start'] }),
  })
}
/** `getClientDependents` on demand: the client modal asks just before a delete or a save that can take a source away. */
export const useCheckClientDependents = () => useMutation({ mutationFn: getClientDependents })
export const useTestClient = () => useMutation({ mutationFn: testClient })
export const useSaveMapping = () =>
  useSaving(({ mapping, existing }: { mapping: RemotePathMappingInput; existing?: string }) => saveMapping(mapping, existing), [keys.mappings])
export const useDeleteMapping = () => useSaving(deleteMapping, [keys.mappings])
export const useSearchReleases = () => useMutation({ mutationFn: searchReleases })
export const useGrab = () => useSaving(createGrab, [keys.grabs], downloadsChanged)
export const useDeleteBlocked = () => useSaving(deleteBlocked, [keys.blocklist])
export const useActOnRequest = () =>
  useSaving(({ requestId, action, reason }: { requestId: string; action: RequestAction; reason?: string }) => actOnRequest(requestId, action, reason), [keys.requests, keys.grabs], downloadsChanged)
export const useRemoveGrab = () =>
  useSaving(({ grab, blocklist }: { grab: string; blocklist: boolean }) => removeGrab(grab, blocklist), [keys.downloadQueue, keys.history, keys.grabs, keys.blocklist, keys.requests], downloadsChanged)
export const useRetryGrabImport = () => useSaving(retryGrabImport, [keys.downloadQueue, keys.history, keys.grabs], downloadsChanged)
export const usePauseGrab = () => useSaving(pauseGrab, [keys.downloadQueue, keys.history, keys.grabs], downloadsChanged)
export const useResumeGrab = () => useSaving(resumeGrab, [keys.downloadQueue, keys.history, keys.grabs], downloadsChanged)
export const useSetLibraryProfile = () =>
  useSaving(({ library, profile }: { library: string; profile: string | null }) => setLibraryProfile(library, profile), [keys.libraryProfiles], (client) => markOld(client, ['request-options']))
export const useCancelRequest = () => useSaving(cancelRequest, [keys.requests], downloadsChanged)

/** The client kinds, in the order the form lists them, with what each needs. `url` is the program's website. */
export const CLIENT_KINDS: { value: ClientKind; label: string; protocol: 'usenet' | 'torrent'; url?: string; port?: number; folders?: boolean; builtin?: boolean; user?: boolean; secret: string }[] = [
  { value: 'sabnzbd', label: 'SABnzbd', protocol: 'usenet', url: 'https://sabnzbd.org', port: 8080, secret: 'API key' },
  { value: 'nzbget', label: 'NZBGet', protocol: 'usenet', url: 'https://nzbget.com', port: 6789, user: true, secret: 'Password' },
  { value: 'qbittorrent', label: 'qBittorrent', protocol: 'torrent', url: 'https://www.qbittorrent.org', port: 8080, user: true, secret: 'Password' },
  { value: 'transmission', label: 'Transmission', protocol: 'torrent', url: 'https://transmissionbt.com', port: 9091, user: true, secret: 'Password' },
  { value: 'deluge', label: 'Deluge', protocol: 'torrent', url: 'https://deluge-torrent.org', port: 8112, secret: 'Password' },
  { value: 'usenet_blackhole', label: 'Usenet blackhole', protocol: 'usenet', folders: true, secret: '' },
  { value: 'torrent_blackhole', label: 'Torrent blackhole', protocol: 'torrent', folders: true, secret: '' },
  { value: 'torrent', label: 'Torrent Engine', protocol: 'torrent', builtin: true, secret: '' },
  { value: 'usenet', label: 'Usenet Engine', protocol: 'usenet', port: 563, builtin: true, user: true, secret: 'Provider password' },
]

export const kindInfo = (kind: string) => CLIENT_KINDS.find((k) => k.value === kind) ?? CLIENT_KINDS[0]!

export function clientEngineName(kind: ClientKind, onDemand: boolean) {
  const info = kindInfo(kind)
  if (!onDemand || !info.builtin) return info.label
  return info.protocol === 'torrent' ? 'Torrent DAV' : 'Usenet DAV'
}

const time = (iso: string) => new Date(iso).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
const at = (iso: string) => {
  const date = new Date(iso)
  return date.toDateString() === new Date().toDateString() ? time(iso) : date.toLocaleString([], { weekday: 'short', hour: '2-digit', minute: '2-digit' })
}

/** The indexer's state in a few words, `undefined` when it is fine. */
export function indexerPause(status: IndexerStatus): string | undefined {
  const until = (iso: string | null) => (iso ? ` until ${at(iso)}` : '')
  switch (status.state) {
    case 'failing': return `Paused${until(status.paused_until)} after ${status.failures} ${status.failures === 1 ? 'failure' : 'failures'}`
    case 'limited': return `Request limit reached${until(status.paused_until)}`
    case 'query_limit': return `Request limit used up${until(status.paused_until)}`
    case 'grab_limit': return `Grab limit used up${until(status.grabs_paused_until)}`
    case 'grabs_limited': return `Download limit reached${until(status.grabs_paused_until)}`
    default: return undefined
  }
}

/** Whether Resume clears the state: pauses can be cleared, used-up limits set on the indexer cannot. */
export const canResume = (status: IndexerStatus) => ['failing', 'limited', 'grabs_limited'].includes(status.state)
