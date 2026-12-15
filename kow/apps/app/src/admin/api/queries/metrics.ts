/* The metrics history (`GET /api/v1/admin/metrics`): process samples held in memory for the last 24 hours. */
import { queryOptions, useQuery } from '@tanstack/react-query'
import { api, type ApiQuery, type components } from '@kow/shared'
import { useRefreshInterval } from '../../prefs'

export type MetricsHistory = components['schemas']['MetricsHistory']
/** A sample that was taken. A bucket without a sample is `null` in the history. */
export type MetricsSample = NonNullable<MetricsHistory['samples'][number]>
type Step = NonNullable<ApiQuery<'get', '/api/v1/admin/metrics'>['step']>

export const metricsKeys = { all: ['metrics'] as const }

export const metricsQuery = (window: string, step: Step) =>
  queryOptions({ queryKey: [...metricsKeys.all, window, step] as const, queryFn: () => api.get('/api/v1/admin/metrics', { query: { window, step } }) })

/** The history for `window` in buckets of `step`, read again at the refresh interval of the preferences. */
export function useMetrics(window: string, step: Step) {
  const refresh = useRefreshInterval()
  return useQuery({ ...metricsQuery(window, step), refetchInterval: refresh })
}
