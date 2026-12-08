import { queryOptions } from '@tanstack/react-query'
import { request } from '@kow/shared'
import type { AccessKey, Schedule } from '../otherApps'

export const accessKeyKeys = { all: ['access-keys'] as const }
export const accessKeysQuery = () =>
  queryOptions({
    queryKey: accessKeyKeys.all,
    queryFn: () => request<{ items: AccessKey[] }>('/api/v1/admin/access-keys').then((r) => r.items),
  })

/** All entries of the schedule list share one query. */
export const scheduleKeys = { all: ['schedules'] as const }
export const schedulesQuery = () =>
  queryOptions({
    queryKey: scheduleKeys.all,
    queryFn: () => request<{ items: Schedule[] }>('/api/v1/admin/schedules').then((r) => r.items),
  })
