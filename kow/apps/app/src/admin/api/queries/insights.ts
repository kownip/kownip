/* Insights (`/api/v1/admin/insights/*`): playback history, the library's growth, delivery and problems over a range. */
import { keepPreviousData, queryOptions, useIsFetching, useQuery, useQueryClient } from '@tanstack/react-query'
import { api, type ApiQuery, type components } from '@kow/shared'

export type InsightsRange = components['schemas']['InsightsRange']
export type InsightsPlayback = components['schemas']['InsightsPlayback']
export type InsightsTitles = components['schemas']['InsightsTitles']
export type InsightsLibrary = components['schemas']['InsightsLibrary']
export type InsightsPeople = components['schemas']['InsightsPeople']
export type InsightsDevices = components['schemas']['InsightsDevices']
export type InsightsBandwidth = components['schemas']['InsightsBandwidth']
export type InsightsProblems = components['schemas']['InsightsProblems']
export type InsightsCount = components['schemas']['InsightsCount']
export type InsightsTitleRef = components['schemas']['InsightsTitleRef']
export type InsightsTitleStat = components['schemas']['InsightsTitleStat']
export type InsightsDay = components['schemas']['InsightsDay']
export type InsightsPeopleSort = NonNullable<ApiQuery<'get', '/api/v1/admin/insights/people'>['sort']>
/** What the People tab adds to the range filters: the name to find, the order and the page (`limit` users from `offset`). */
export type InsightsPeopleParams = Pick<ApiQuery<'get', '/api/v1/admin/insights/people'>, 'q' | 'sort' | 'limit' | 'offset'>
export type InsightsSort = NonNullable<ApiQuery<'get', '/api/v1/admin/insights/titles'>['sort']>

/** The parameters every insights call takes: the start of the range, its end (left out: now), the time zone that cuts
    the buckets, and the optional library and user filters. */
export type InsightsFilters = ApiQuery<'get', '/api/v1/admin/insights/playback'>

export const insightsKeys = {
  all: ['insights'] as const,
  tab: (tab: string, filters: InsightsFilters, extra?: string) => ['insights', tab, filters, extra ?? null] as const,
}

export const insightsPlaybackQuery = (query: InsightsFilters) =>
  queryOptions({ queryKey: insightsKeys.tab('playback', query), queryFn: () => api.get('/api/v1/admin/insights/playback', { query }) })

export const insightsTitlesQuery = (query: InsightsFilters, sort: InsightsSort) =>
  queryOptions({ queryKey: insightsKeys.tab('titles', query, sort), queryFn: () => api.get('/api/v1/admin/insights/titles', { query: { ...query, sort } }) })

export const insightsLibraryQuery = (query: InsightsFilters) =>
  queryOptions({ queryKey: insightsKeys.tab('library', query), queryFn: () => api.get('/api/v1/admin/insights/library', { query }) })

export const insightsPeopleQuery = (query: InsightsFilters, params: InsightsPeopleParams = {}) =>
  queryOptions({
    queryKey: insightsKeys.tab('people', query, JSON.stringify(params)),
    queryFn: () => api.get('/api/v1/admin/insights/people', { query: { ...query, ...params } }),
  })

export const insightsDevicesQuery = (query: InsightsFilters) =>
  queryOptions({ queryKey: insightsKeys.tab('devices', query), queryFn: () => api.get('/api/v1/admin/insights/devices', { query }) })

export const insightsBandwidthQuery = (query: InsightsFilters) =>
  queryOptions({ queryKey: insightsKeys.tab('bandwidth', query), queryFn: () => api.get('/api/v1/admin/insights/bandwidth', { query }) })

export const insightsProblemsQuery = (query: InsightsFilters) =>
  queryOptions({ queryKey: insightsKeys.tab('problems', query), queryFn: () => api.get('/api/v1/admin/insights/problems', { query }) })

/* A change of range or filter keeps the last answer on screen until the new one arrives, so the charts do not drop to a
   skeleton and back (`isPlaceholderData` says the figures are the old ones). Insights do not poll: history only grows
   while people watch, and the page has a Refresh button. */
const keep = { placeholderData: keepPreviousData, staleTime: 60_000 } as const

export const useInsightsPlayback = (query: InsightsFilters) => useQuery({ ...insightsPlaybackQuery(query), ...keep })
export const useInsightsTitles = (query: InsightsFilters, sort: InsightsSort) => useQuery({ ...insightsTitlesQuery(query, sort), ...keep })
export const useInsightsLibrary = (query: InsightsFilters) => useQuery({ ...insightsLibraryQuery(query), ...keep })
export const useInsightsPeople = (query: InsightsFilters, params?: InsightsPeopleParams) => useQuery({ ...insightsPeopleQuery(query, params), ...keep })
export const useInsightsDevices = (query: InsightsFilters) => useQuery({ ...insightsDevicesQuery(query), ...keep })
export const useInsightsBandwidth = (query: InsightsFilters) => useQuery({ ...insightsBandwidthQuery(query), ...keep })
export const useInsightsProblems = (query: InsightsFilters) => useQuery({ ...insightsProblemsQuery(query), ...keep })

/** Refresh: asks moss again for the tab on screen (the others are read again when they open), and whether a read is
    under way. */
export function useRefreshInsights() {
  const client = useQueryClient()
  const fetching = useIsFetching({ queryKey: insightsKeys.all }) > 0
  return { refresh: () => client.invalidateQueries({ queryKey: insightsKeys.all }), fetching }
}
