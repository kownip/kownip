/* Indexers, release search and requests (moss `docs/downloaders.md`). Types come from the pinned spec. */
import { useMutation, useQuery } from '@tanstack/react-query'
import { downloadsChanged, markOld } from '../../changed'
import { pollWhile, request, type components } from '@kow/shared'
import { acquisitionKeys } from './queries/acquisitionKeys'
import type { Grab } from './queries/downloads'
import { useSaving } from './useSaving'

type S = components['schemas']
export type Indexer = S['Indexer']
export type IndexerInput = S['IndexerInput']
export type IndexerTestResult = S['IndexerTestResult']
export type IndexerStatus = S['IndexerStatus']
export type ReleaseSearchInput = S['ReleaseSearchInput']
export type ReleaseSearchResult = S['ReleaseSearchResult']
export type FoundRelease = S['FoundRelease']
export type GrabInput = S['GrabInput']
export type TitleRequest = S['TitleRequest']
const INDEXERS = '/api/v1/admin/indexers'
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

export const searchReleases = (input: ReleaseSearchInput) =>
  request<ReleaseSearchResult>('/api/v1/admin/release-searches', { method: 'POST', body: input })
export const createGrab = (grab: GrabInput) => request<Grab>('/api/v1/admin/grabs', { method: 'POST', body: grab })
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

export const useIndexers = () => useQuery({ queryKey: acquisitionKeys.indexers, queryFn: listIndexers })
export const useLibraryProfiles = () => useQuery({ queryKey: acquisitionKeys.libraryProfiles, queryFn: listLibraryProfiles })
/** A request that moves on its own: moss searches for it or downloads it. */
const requestBusy = (r: TitleRequest) => r.searching || r.state === 'grabbed'
/** Requests are polled: a user can ask at any time, and moss moves them on its own as it searches and imports. Every 10
    seconds while one is searching or downloading, else every minute. */
export const useRequests = (filter: RequestFilter = {}) =>
  useQuery({
    queryKey: [...acquisitionKeys.requests, filter.states?.join(',') ?? '', filter.limit ?? 0],
    queryFn: () => listRequests(filter),
    refetchInterval: pollWhile<RequestPage>((d) => !!d?.items.some(requestBusy)),
  })
/** The requests waiting for approval: the Requests page's first section and the rail's badge share this query. */
export const PENDING_REQUESTS: RequestFilter = { states: ['pending'], limit: 12 }
export const useRequest = (requestId: string | undefined) =>
  useQuery({
    queryKey: [...acquisitionKeys.requests, 'one', requestId],
    queryFn: () => getRequest(requestId!),
    enabled: !!requestId,
    refetchInterval: pollWhile<TitleRequest>((r) => !!r && requestBusy(r)),
  })

export const useSaveIndexer = () =>
  useSaving(({ indexer, existing }: { indexer: IndexerInput; existing?: string }) => saveIndexer(indexer, existing), [acquisitionKeys.indexers])
export const useDeleteIndexer = () => useSaving(deleteIndexer, [acquisitionKeys.indexers])
export const useTestIndexer = () => useSaving(testIndexer, [acquisitionKeys.indexers])
export const useResumeIndexer = () => useSaving(resumeIndexer, [acquisitionKeys.indexers])
export const useSearchReleases = () => useMutation({ mutationFn: searchReleases })
export const useGrab = () => useSaving(createGrab, [acquisitionKeys.grabs], downloadsChanged)
export const useActOnRequest = () =>
  useSaving(({ requestId, action, reason }: { requestId: string; action: RequestAction; reason?: string }) => actOnRequest(requestId, action, reason), [acquisitionKeys.requests, acquisitionKeys.grabs], downloadsChanged)
export const useSetLibraryProfile = () =>
  useSaving(({ library, profile }: { library: string; profile: string | null }) => setLibraryProfile(library, profile), [acquisitionKeys.libraryProfiles], (client) => markOld(client, ['request-options']))
export const useCancelRequest = () => useSaving(cancelRequest, [acquisitionKeys.requests], downloadsChanged)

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
