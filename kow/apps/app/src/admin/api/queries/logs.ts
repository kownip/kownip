/* The server log and its files. Admin only. */
import { keepPreviousData, skipToken, useQuery } from '@tanstack/react-query'
import { useState } from 'react'
import { POLL, api, apiUrl, errorFromResponse, fetchOrNetworkError, getConfig, requestInfo, type ApiQuery, type components } from '@kow/shared'

export type LogRow = components['schemas']['LogRow']
export type LogStatus = components['schemas']['LogStatus']

/** The filters of the Logs page. Empty strings mean "any". */
export interface LogFilter {
  level: '' | 'debug' | 'info' | 'warn' | 'error'
  /** How far back: `1h`, `24h`, `7d`, or empty for all. Text search needs one. */
  since: '' | '1h' | '24h' | '7d'
  requestId: string
  job: string
  q: string
}

export const EMPTY_FILTER: LogFilter = { level: '', since: '', requestId: '', job: '', q: '' }

const SINCE_MS: Record<Exclude<LogFilter['since'], ''>, number> = { '1h': 3_600_000, '24h': 86_400_000, '7d': 604_800_000 }

/** The query of `GET /api/v1/admin/logs`. A text search with no time range searches the last 24 hours, because the server
    needs a window for it. */
export function logQuery(filter: LogFilter, cursor: string | undefined, limit: number, now: Date): ApiQuery<'get', '/api/v1/admin/logs'> {
  const since = filter.since || (filter.q.trim() ? '24h' : '')
  return {
    level: filter.level || undefined,
    from: since ? new Date(now.getTime() - SINCE_MS[since]).toISOString() : undefined,
    request_id: filter.requestId.trim() || undefined,
    job: filter.job.trim() || undefined,
    q: filter.q.trim() || undefined,
    cursor,
    limit,
  }
}

export const LOG_PAGE_SIZE = 100

/** One page of the stored log, newest first, with a pager that keeps the cursors it has visited. A new filter
    starts again at the newest page. */
export function useLogs(filter: LogFilter) {
  const scope = JSON.stringify(filter)
  const [state, setState] = useState<{ scope: string; cursors: (string | undefined)[] }>({ scope, cursors: [undefined] })
  if (state.scope !== scope) setState({ scope, cursors: [undefined] })
  const cursors = state.scope === scope ? state.cursors : [undefined]
  const cursor = cursors[cursors.length - 1]
  const first = cursors.length === 1
  const query = useQuery({
    queryKey: ['logs', scope, cursor],
    queryFn: () => api.get('/api/v1/admin/logs', { query: logQuery(filter, cursor, LOG_PAGE_SIZE, new Date()) }),
    placeholderData: keepPreviousData,
    // Only the newest page changes; older pages stay as they were.
    refetchInterval: first ? POLL.active : false,
  })
  const next = query.data?.next_cursor ?? undefined
  return {
    query,
    pageNumber: cursors.length,
    hasOlder: next !== undefined,
    hasNewer: !first,
    older: () => { if (next) setState({ scope, cursors: [...cursors, next] }) },
    newer: () => setState({ scope, cursors: cursors.slice(0, -1) }),
  }
}

export function useLogStatus() {
  return useQuery({
    queryKey: ['log-status'],
    queryFn: () => api.get('/api/v1/admin/logs/status'),
    refetchInterval: POLL.slow,
  })
}

/** The server writes to its log files all the time, and no action here tells when: opening the list, or a file, reads it
    as it is then. */
export function useLogFiles() {
  return useQuery({
    queryKey: ['log-files'],
    staleTime: 0,
    queryFn: () => api.get('/api/v1/admin/logs/files'),
  })
}

/** Where the browser downloads a log file. */
export const logFileHref = (name: string) => `${getConfig().apiBase}${apiUrl('/api/v1/admin/logs/files/{name}', { path: { name }, query: { download: '1' } })}`

/** A log file as text, not JSON: the last `tail` lines. */
export async function getLogFile(name: string, tail: number): Promise<string> {
  const path = apiUrl('/api/v1/admin/logs/files/{name}', { path: { name }, query: { tail } })
  const info = requestInfo('GET', path)
  const res = await fetchOrNetworkError(`${getConfig().apiBase}${path}`, { headers: { Accept: 'text/plain' } }, info)
  const text = await res.text()
  if (!res.ok) {
    let payload: unknown
    try {
      payload = JSON.parse(text)
    } catch {
      payload = undefined
    }
    throw errorFromResponse(res, payload, info)
  }
  return text
}

export function useLogFile(name: string | undefined, tail: number) {
  return useQuery({
    queryKey: ['log-file', name, tail],
    staleTime: 0,
    queryFn: name === undefined ? skipToken : () => getLogFile(name, tail),
  })
}
