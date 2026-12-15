/* Live activity on the Insights page: the open playback sessions (`GET /api/v1/admin/streams`) and the process metrics
   of the last 24 hours (`GET /api/v1/admin/metrics`). The keys sit under `insights`, so the page's Refresh reads them
   again too. The admin has no live-update channel for sessions (the log stream is the only one), so the tab polls. */
import { keepPreviousData, queryOptions, useQuery } from '@tanstack/react-query'
import { api, type components } from '@kow/shared'
import { insightsKeys } from './insights'

export type Streams = components['schemas']['Streams']
export type StreamSession = components['schemas']['StreamSession']
export type MetricsHistory = components['schemas']['MetricsHistory']

/** How often the open tab asks again. */
export const LIVE_POLL_MS = 5_000

export const streamsQuery = () =>
  queryOptions({ queryKey: [...insightsKeys.all, 'live', 'streams'] as const, queryFn: () => api.get('/api/v1/admin/streams') })

/** The last 24 hours in buckets of 5 minutes: 288 points, enough for a chart and light to read. */
export const metricsQuery = () =>
  queryOptions({
    queryKey: [...insightsKeys.all, 'live', 'metrics'] as const,
    queryFn: () => api.get('/api/v1/admin/metrics', { query: { window: '24h', step: '5m' } }),
  })

export const useStreams = () => useQuery({ ...streamsQuery(), refetchInterval: LIVE_POLL_MS, placeholderData: keepPreviousData })
export const useMetricsHistory = () => useQuery({ ...metricsQuery(), refetchInterval: LIVE_POLL_MS * 6, placeholderData: keepPreviousData })
