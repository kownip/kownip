import { queryOptions, skipToken } from '@tanstack/react-query'
import { issueKeys, issueSummaryKeys, issuesKeys, request } from '@kow/shared'
import type { Issue, IssuePage, IssueStatus } from '../diagnostics'

export const issueSummaryQuery = () =>
  queryOptions({ queryKey: issueSummaryKeys.all, queryFn: () => request<{ open: number; total: number }>('/api/v1/admin/issues/summary') })

export const issuesQuery = (status: IssueStatus | 'all') =>
  queryOptions({ queryKey: issuesKeys.list(status), queryFn: () => request<IssuePage>(`/api/v1/admin/issues?status=${status}&limit=200`) })

export const issueQuery = (id: string | undefined) =>
  queryOptions({ queryKey: issueKeys.one(id), queryFn: id === undefined ? skipToken : () => request<Issue>(`/api/v1/admin/issues/${encodeURIComponent(id)}`) })
