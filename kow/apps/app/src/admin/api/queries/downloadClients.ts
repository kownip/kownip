/* The download clients, the remote path mappings and the fast start stores (moss `docs/downloaders.md`). */
import { api, pollWhile, type Defaulted, type components } from '@kow/shared'
import { acquisitionKeys } from './acquisitionKeys'
import { useSaving } from '../useSaving'
import { downloadsChanged, titleFilesChanged } from '../../../changed'
import { useQuery, skipToken, type QueryClient, useQueryClient, useMutation } from '@tanstack/react-query'

type S = components['schemas']
export type DownloadClient = S['DownloadClient']
export type ClientKind = DownloadClient['kind']
/** Spec gap: these fields have a default, so the generated type requires them. moss refuses `verify`, `on_unhealthy`,
    `repair` and the fast start fields on every kind except `usenet`, so a client of another kind must leave them out. */
export type DownloadClientInput = Defaulted<S['DownloadClientInput'],
  | 'verify' | 'on_unhealthy' | 'repair' | 'on_import_failure' | 'redownload_failed'
  | 'fast_start' | 'fast_start_bytes' | 'fast_start_head_bytes' | 'fast_start_tail_bytes' | 'fast_start_max_age_days'
  | 'prefetch_continue' | 'prefetch_next_episode' | 'prefetch_hover' | 'prefetch_title_open' | 'prefetch_connections'
  | 'prefetch_hover_dwell_ms' | 'prefetch_per_minute' | 'idle_connections'>
export type DownloadClientTestResult = S['DownloadClientTestResult']
export type DownloadItem = S['DownloadItem']
export type RemotePathMapping = S['RemotePathMapping']
export type RemotePathMappingInput = S['RemotePathMappingInput']
export type ClientDependents = S['ClientDependents']
export type FastStartStats = S['FastStartStats']
/** What happens to library files that lose their source when a client is deleted or its provider changes: `keep`
    leaves them (they cannot play until a client has the source again); `redownload` removes them and searches again. */
export type DependentsChoice = components['parameters']['ClientDependents']

const clientBody = (client: DownloadClientInput) => client as S['DownloadClientInput']
const saveClient = (client: DownloadClientInput, id?: string, dependents?: DependentsChoice) =>
  id
    ? api.put('/api/v1/admin/download-clients/{id}', { path: { id }, query: { dependents }, body: clientBody(client) })
    : api.post('/api/v1/admin/download-clients', { body: clientBody(client) })
const deleteClient = ({ client, dependents }: { client: string; dependents?: DependentsChoice }) =>
  api.delete('/api/v1/admin/download-clients/{id}', { path: { id: client }, query: { dependents } })
/** The library files, films, episodes and open downloads that lose their source if the client goes or its provider changes. */
const getClientDependents = (id: string) => api.get('/api/v1/admin/download-clients/{id}/dependents', { path: { id } })
const testClient = (client: DownloadClientInput) => api.post('/api/v1/admin/download-client-tests', { body: clientBody(client) })
const clearFastStart = (id: string) => api.delete('/api/v1/admin/download-clients/{id}/fast-start', { path: { id } })
const saveMapping = (body: RemotePathMappingInput, id?: string) =>
  id ? api.put('/api/v1/admin/remote-path-mappings/{id}', { path: { id }, body }) : api.post('/api/v1/admin/remote-path-mappings', { body })
const deleteMapping = (id: string) => api.delete('/api/v1/admin/remote-path-mappings/{id}', { path: { id } })

export const useClients = () => useQuery({ queryKey: acquisitionKeys.clients, queryFn: () => api.get('/api/v1/admin/download-clients') })

export const useMappings = () => useQuery({ queryKey: acquisitionKeys.mappings, queryFn: () => api.get('/api/v1/admin/remote-path-mappings') })

/** The fast start store of a built-in Usenet client. Clients of one provider share one store. The key is under the
    clients key, so a client save reads it again. Off without a client (a client not saved yet). */
export const useFastStart = (client: string | undefined) =>
  useQuery({
    queryKey: [...acquisitionKeys.clients, 'fast-start', client],
    queryFn: client ? () => api.get('/api/v1/admin/download-clients/{id}/fast-start', { path: { id: client } }) : skipToken,
  })

/** The client's items, read live from the client; every 10 seconds while one downloads or is checked, else every minute. */
export const useClientItems = (client: string | undefined) =>
  useQuery({
    queryKey: ['client-items', client],
    queryFn: client ? () => api.get('/api/v1/admin/download-clients/{id}/items', { path: { id: client } }) : skipToken,
    refetchInterval: pollWhile<{ items: DownloadItem[] }>((d) => !!d?.items.some((i) => i.status === 'downloading' || i.status === 'checking')),
  })

/** A client that loses its provider can take the source of library files away, and moss can remove and search them again. */
const clientsChanged = (client: QueryClient) => { downloadsChanged(client); titleFilesChanged(client) }

export const useSaveClient = () =>
  useSaving(({ client, existing, dependents }: { client: DownloadClientInput; existing?: string; dependents?: DependentsChoice }) => saveClient(client, existing, dependents), [acquisitionKeys.clients], clientsChanged)

export const useDeleteClient = () => useSaving(deleteClient, [acquisitionKeys.clients], clientsChanged)

export const useClearFastStart = () => {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: clearFastStart,
    // Every client of the provider shows the same store.
    onSuccess: () => queryClient.invalidateQueries({ queryKey: [...acquisitionKeys.clients, 'fast-start'] }),
  })
}

/** `getClientDependents` on demand: the client modal asks just before a delete or a save that can take a source away. */
export const useCheckClientDependents = () => useMutation({ mutationFn: getClientDependents })

export const useTestClient = () => useMutation({ mutationFn: testClient })

export const useSaveMapping = () =>
  useSaving(({ mapping, existing }: { mapping: RemotePathMappingInput; existing?: string }) => saveMapping(mapping, existing), [acquisitionKeys.mappings])

export const useDeleteMapping = () => useSaving(deleteMapping, [acquisitionKeys.mappings])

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
