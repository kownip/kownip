import { queryOptions, skipToken, useQuery } from '@tanstack/react-query'
import { request, useAuth, type components } from '@kow/shared'

type SeriesMonitoring = components['schemas']['SeriesMonitoring']

export const ADMIN = '/api/v1/admin'
export const monitoringKey = (seriesId: string | undefined) => ['series-monitoring', seriesId] as const

const loadSeriesMonitoring = (seriesId: string) => request<SeriesMonitoring>(`${ADMIN}/series/${encodeURIComponent(seriesId)}/monitoring`)

/** The monitored flags of a series. An id of `undefined` gives a query that does not run. */
export const monitoringQuery = (seriesId: string | undefined) =>
  queryOptions({ queryKey: monitoringKey(seriesId), queryFn: seriesId === undefined ? skipToken : () => loadSeriesMonitoring(seriesId) })

/** moss's rule: search wants an episode only when the series, its season and the episode are all monitored. */
export function isWanted(data: SeriesMonitoring, seasonNumber: number, number: number): boolean {
  const e = data.episodes.find((x) => x.season === seasonNumber && x.number === number)
  const s = data.seasons.find((x) => x.number === seasonNumber)
  return data.monitored && (!s || s.monitored) && (!e || e.monitored)
}

/** The monitored flags of a series, to dim the rows that search does not want. For an administrator only: for anyone
    else `on` is false and nothing is loaded. The Monitoring dialog (MonitoringDialog.tsx) changes the flags. */
export function useSeriesMonitoring(seriesId: string) {
  const { state } = useAuth()
  const on = state.status === 'signedIn' && state.user.is_admin
  const query = useQuery({ ...monitoringQuery(seriesId), enabled: on })
  const data = on ? query.data : undefined

  const episode = (seasonNumber: number, number: number) => data?.episodes.find((e) => e.season === seasonNumber && e.number === number)
  /** moss's rule: search wants an episode only when the series, its season and the episode are all monitored.
      True when the flags are not known. */
  const wanted = (seasonNumber: number, number: number) => !data || isWanted(data, seasonNumber, number)

  return { on, episode, wanted }
}

export type Monitoring = ReturnType<typeof useSeriesMonitoring>
