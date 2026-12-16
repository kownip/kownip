/* Every user's title requests, as the portal handles them. */
import { api, pollWhile, type ApiAnswer } from '@kow/shared'
import { approveRequest, cancelRequest, declineRequest, searchRequest, type TitleRequest } from '../../../queries/requests'
import { useQuery, skipToken } from '@tanstack/react-query'
import { downloadsChanged } from '../../../changed'
import { useStreamLive } from '../../../events/EventStream'
import { useSaving } from '../useSaving'
import { acquisitionKeys } from './acquisitionKeys'

export type { TitleRequest }
export type RequestState = TitleRequest['state']
/** `total` counts every match and ignores `limit`. Only `pending` alone lists the oldest first; every other filter
    lists the newest change first. */
export type RequestPage = ApiAnswer<'get', '/api/v1/requests'>
/** Which requests a list asks for: every user's (or `userId`'s), in `states` (all states when empty), at most `limit` of them. */
export type RequestFilter = { states?: readonly RequestState[]; limit?: number; userId?: string }
const listRequests = ({ states, limit, userId }: RequestFilter) =>
  api.get('/api/v1/requests', { query: { all: true, user_id: userId, state: states?.join(',') || undefined, limit: limit || undefined } })

export type RequestAction = 'approve' | 'decline' | 'search'
/** `reason` goes only with `decline`. */
const actOnRequest = (id: string, action: RequestAction, reason?: string) =>
  action === 'approve' ? approveRequest(id) : action === 'decline' ? declineRequest(id, reason) : searchRequest(id)

/** A request that moves on its own: moss searches for it or downloads it. */
const requestBusy = (r: TitleRequest) => r.searching || r.state === 'grabbed'

/** A user can ask at any time, and moss moves requests on its own as it searches and imports: a request change refetches
    the list. While the event stream is down it is polled, every 10 seconds while one is searching or downloading, else
    every minute. `enabled` false asks nothing. */
export function useRequests(filter: RequestFilter = {}, enabled = true) {
  const live = useStreamLive('request')
  return useQuery({
    queryKey: [...acquisitionKeys.requests, filter.states?.join(',') ?? '', filter.limit ?? 0, filter.userId ?? ''],
    queryFn: () => listRequests(filter),
    enabled,
    refetchInterval: live ? false : pollWhile<RequestPage>((d) => !!d?.items.some(requestBusy)),
  })
}

/** The requests waiting for approval: the Requests page's first section and the rail's badge share this query. */
export const PENDING_REQUESTS: RequestFilter = { states: ['pending'], limit: 12 }

export function useRequest(requestId: string | undefined) {
  const live = useStreamLive('request')
  return useQuery({
    queryKey: [...acquisitionKeys.requests, 'one', requestId],
    queryFn: requestId ? () => api.get('/api/v1/requests/{id}', { path: { id: requestId } }) : skipToken,
    refetchInterval: live ? false : pollWhile<TitleRequest>((r) => !!r && requestBusy(r)),
  })
}

export const useActOnRequest = () =>
  useSaving(({ requestId, action, reason }: { requestId: string; action: RequestAction; reason?: string }) => actOnRequest(requestId, action, reason), [acquisitionKeys.requests, acquisitionKeys.grabs], downloadsChanged)

export const useCancelRequest = () => useSaving(cancelRequest, [acquisitionKeys.requests], downloadsChanged)
