/* The server log, its files and the issues users send. Admin only. */
import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { useEffect, useRef, useState } from 'react'
import { errorFromResponse, fetchOrNetworkError, getConfig, request, requestInfo, type components } from '@kow/shared'

export type LogRow = components['schemas']['LogRow']
export type LogPage = components['schemas']['LogPage']
export type LogStatus = components['schemas']['LogStatus']
export type LogFile = components['schemas']['LogFileList']['items'][number]
export type Issue = components['schemas']['Issue']
export type IssuePage = components['schemas']['IssuePage']
export type IssueStatus = Issue['status']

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

/** The query string for `GET /api/v1/admin/logs`. A text search with no time range searches the last 24 hours, because
    the server needs a window for it. */
export function logQuery(filter: LogFilter, cursor: string | undefined, limit: number, now: Date): string {
  const params = new URLSearchParams()
  if (filter.level) params.set('level', filter.level)
  const since = filter.since || (filter.q.trim() ? '24h' : '')
  if (since) params.set('from', new Date(now.getTime() - SINCE_MS[since]).toISOString())
  if (filter.requestId.trim()) params.set('request_id', filter.requestId.trim())
  if (filter.job.trim()) params.set('job', filter.job.trim())
  if (filter.q.trim()) params.set('q', filter.q.trim())
  if (cursor) params.set('cursor', cursor)
  params.set('limit', String(limit))
  return params.toString()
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
    queryFn: () => request<LogPage>(`/api/v1/admin/logs?${logQuery(filter, cursor, LOG_PAGE_SIZE, new Date())}`),
    placeholderData: keepPreviousData,
    // Only the newest page changes; older pages stay as they were.
    refetchInterval: first ? 10_000 : false,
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
    queryFn: () => request<LogStatus>('/api/v1/admin/logs/status'),
    refetchInterval: 30_000,
  })
}

/** The server writes to its log files all the time, and no action here tells when: opening the list, or a file, reads it
    as it is then. */
export function useLogFiles() {
  return useQuery({
    queryKey: ['log-files'],
    staleTime: 0,
    queryFn: () => request<components['schemas']['LogFileList']>('/api/v1/admin/logs/files'),
  })
}

/** A log file as text: the last `tail` lines. */
export async function getLogFile(name: string, tail?: number): Promise<string> {
  const path = `/api/v1/admin/logs/files/${encodeURIComponent(name)}${tail ? `?tail=${tail}` : ''}`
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
    queryFn: () => getLogFile(name ?? '', tail),
    enabled: name !== undefined,
  })
}

/** The issue counts for the side rail badge: asked about every minute while the portal is open. */
export function useIssueSummary() {
  return useQuery({
    queryKey: ['issue-summary'],
    queryFn: () => request<{ open: number; total: number }>('/api/v1/admin/issues/summary'),
    refetchInterval: 60_000,
  })
}

/** The issue list. It has no timer of its own: it refetches when the badge's counts change. */
export function useIssues(status: IssueStatus | 'all') {
  const queryClient = useQueryClient()
  const summary = useIssueSummary().data
  const counts = summary ? `${summary.open}:${summary.total}` : undefined
  const seen = useRef(counts)
  useEffect(() => {
    if (counts === undefined) return
    if (seen.current !== undefined && seen.current !== counts) void queryClient.invalidateQueries({ queryKey: ['issues'] })
    seen.current = counts
  }, [counts, queryClient])
  return useQuery({
    queryKey: ['issues', status],
    queryFn: () => request<IssuePage>(`/api/v1/admin/issues?status=${status}&limit=200`),
  })
}

export function useIssue(id: string | undefined) {
  return useQuery({
    queryKey: ['issue', id],
    queryFn: () => request<Issue>(`/api/v1/admin/issues/${encodeURIComponent(id ?? '')}`),
    enabled: id !== undefined,
  })
}

function useIssueRefresh() {
  const queries = useQueryClient()
  return () => {
    void queries.invalidateQueries({ queryKey: ['issues'] })
    void queries.invalidateQueries({ queryKey: ['issue-summary'] })
  }
}

export function useSetIssueStatus() {
  const refresh = useIssueRefresh()
  const queries = useQueryClient()
  return useMutation({
    mutationFn: ({ id, status }: { id: string; status: IssueStatus }) =>
      request<Issue>(`/api/v1/admin/issues/${encodeURIComponent(id)}`, { method: 'PATCH', body: { status } }),
    onSuccess: (issue) => {
      queries.setQueryData(['issue', issue.id], issue)
      refresh()
    },
  })
}

export function useDeleteIssue() {
  const refresh = useIssueRefresh()
  return useMutation({
    mutationFn: (id: string) => request<void>(`/api/v1/admin/issues/${encodeURIComponent(id)}`, { method: 'DELETE' }),
    onSuccess: refresh,
  })
}
