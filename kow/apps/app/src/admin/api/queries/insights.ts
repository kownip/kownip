/* Insights (`/api/v1/admin/insights/*`): playback history, the library's growth, delivery and problems over a range. */
import { pagesFor } from '../../components/pageCount'
import { usePageNumber } from './pageNumber'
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
export type InsightsHistory = components['schemas']['InsightsHistory']
export type InsightsHistoryItem = InsightsHistory['items'][number]
export type InsightsEpisodeRef = components['schemas']['InsightsEpisodeRef']
export type InsightsTitle = components['schemas']['InsightsTitle']
export type InsightsPerson = components['schemas']['InsightsPerson']
export type InsightsSort = NonNullable<ApiQuery<'get', '/api/v1/admin/insights/titles'>['sort']>

/** The parameters every insights call takes: the start of the range, its end (left out: now), the time zone that cuts
    the buckets, and the optional library and user filters. */
export type InsightsFilters = ApiQuery<'get', '/api/v1/admin/insights/playback'>

/** The filters of the three tabs that list sessions by a label (devices, bandwidth, problems): the range filters and
    `min_sessions`, which leaves out the rows with fewer sessions. */
export type InsightsSessionFilters = ApiQuery<'get', '/api/v1/admin/insights/devices'>
/** What the Problems tab adds: how the refused starts are grouped. */
export type InsightsProblemFilters = ApiQuery<'get', '/api/v1/admin/insights/problems'>
export type RefusalGroup = NonNullable<InsightsProblemFilters['group_by']>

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

export const insightsDevicesQuery = (query: InsightsSessionFilters) =>
  queryOptions({ queryKey: insightsKeys.tab('devices', query), queryFn: () => api.get('/api/v1/admin/insights/devices', { query }) })

export const insightsBandwidthQuery = (query: InsightsSessionFilters) =>
  queryOptions({ queryKey: insightsKeys.tab('bandwidth', query), queryFn: () => api.get('/api/v1/admin/insights/bandwidth', { query }) })

export const insightsProblemsQuery = (query: InsightsProblemFilters) =>
  queryOptions({ queryKey: insightsKeys.tab('problems', query), queryFn: () => api.get('/api/v1/admin/insights/problems', { query }) })

/** What the History page narrows the list by, besides the range filters. */
export type InsightsHistoryFilters = InsightsFilters & Pick<ApiQuery<'get', '/api/v1/admin/insights/history'>, 'title_kind' | 'title_id' | 'client_name' | 'play_method' | 'failed_start'>

/** One page of the play history by its number (from 1). The answer holds the number of the page its rows are from. */
export const insightsHistoryQuery = (query: InsightsHistoryFilters, page: number, limit: number) =>
  queryOptions({
    queryKey: insightsKeys.tab('history', query, `${limit}:${page}`),
    queryFn: async () => ({ ...(await api.get('/api/v1/admin/insights/history', { query: { ...query, limit, offset: (page - 1) * limit } })), page }),
  })

export type InsightsTitleKind = InsightsTitleRef['kind']

/** One movie or show. The user filter narrows it to one person's plays. */
export const insightsTitleQuery = (kind: InsightsTitleKind, id: string, query: InsightsFilters) =>
  queryOptions({
    queryKey: insightsKeys.tab('title', query, `${kind}:${id}`),
    queryFn: () => api.get('/api/v1/admin/insights/titles/{kind}/{id}', { path: { kind, id }, query }),
  })

/** One person. The path names the user, so the query has no `user_id`. */
export const insightsPersonQuery = (userId: string, filters: InsightsFilters) => {
  const query: InsightsFilters = { ...filters }
  delete query.user_id
  return queryOptions({
    queryKey: insightsKeys.tab('person', query, userId),
    queryFn: () => api.get('/api/v1/admin/insights/people/{user_id}', { path: { user_id: userId }, query }),
  })
}

/* A change of range or filter keeps the last answer on screen until the new one arrives, so the charts do not drop to a
   skeleton and back (`isPlaceholderData` says the figures are the old ones). Insights do not poll: history only grows
   while people watch, and the page has a Refresh button. */
const keep = { placeholderData: keepPreviousData, staleTime: 60_000 } as const

export const useInsightsPlayback = (query: InsightsFilters) => useQuery({ ...insightsPlaybackQuery(query), ...keep })
export const useInsightsTitles = (query: InsightsFilters, sort: InsightsSort) => useQuery({ ...insightsTitlesQuery(query, sort), ...keep })
export const useInsightsLibrary = (query: InsightsFilters) => useQuery({ ...insightsLibraryQuery(query), ...keep })
export const useInsightsPeople = (query: InsightsFilters, params?: InsightsPeopleParams) => useQuery({ ...insightsPeopleQuery(query, params), ...keep })
export const useInsightsDevices = (query: InsightsSessionFilters) => useQuery({ ...insightsDevicesQuery(query), ...keep })
export const useInsightsBandwidth = (query: InsightsSessionFilters) => useQuery({ ...insightsBandwidthQuery(query), ...keep })
export const useInsightsProblems = (query: InsightsProblemFilters) => useQuery({ ...insightsProblemsQuery(query), ...keep })

/** The play history a page at a time. Another filter starts again at page 1. */
export function useInsightsHistory(filters: InsightsHistoryFilters, limit: number) {
  const { page, go, keepWithin } = usePageNumber(JSON.stringify(filters))
  const query = useQuery({ ...insightsHistoryQuery(filters, page, limit), ...keep })
  const pages = pagesFor(query.data?.total ?? 0, limit)
  if (query.data && !query.isPlaceholderData) keepWithin(pages)
  return { query, page, pages, go }
}
export const useInsightsTitle = (kind: InsightsTitleKind, id: string, query: InsightsFilters) => useQuery({ ...insightsTitleQuery(kind, id, query), staleTime: 60_000 })
export const useInsightsPerson = (userId: string, query: InsightsFilters) => useQuery({ ...insightsPersonQuery(userId, query), staleTime: 60_000 })

/** Refresh: asks moss again for the tab on screen (the others are read again when they open), and whether a read is
    under way. */
export function useRefreshInsights() {
  const client = useQueryClient()
  const fetching = useIsFetching({ queryKey: insightsKeys.all }) > 0
  return { refresh: () => client.invalidateQueries({ queryKey: insightsKeys.all }), fetching }
}
