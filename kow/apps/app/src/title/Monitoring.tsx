import { useQuery, useQueryClient } from '@tanstack/react-query'
import { BookmarkIcon, request, useAuth, useErrorToast, type components } from '@kow/shared'
import { isDemo } from './demo'

type SeriesMonitoring = components['schemas']['SeriesMonitoring']
type SeasonMonitoring = components['schemas']['SeasonMonitoring']
type EpisodeMonitoring = components['schemas']['EpisodeMonitoring']

const ADMIN = '/api/v1/admin'
export const monitoringKey = (seriesId: string) => ['series-monitoring', seriesId] as const

export const loadSeriesMonitoring = (seriesId: string) => request<SeriesMonitoring>(`${ADMIN}/series/${encodeURIComponent(seriesId)}/monitoring`)

/** moss's rule: search wants an episode only when the series, its season and the episode are all monitored. */
export function isWanted(data: SeriesMonitoring, seasonNumber: number, number: number): boolean {
  const e = data.episodes.find((x) => x.season === seasonNumber && x.number === number)
  const s = data.seasons.find((x) => x.number === seasonNumber)
  return data.monitored && (!s || s.monitored) && (!e || e.monitored)
}

/** The monitored flags of a series, and the toggles that change them. For an administrator only: for anyone else
    `on` is false and nothing is loaded. */
export function useSeriesMonitoring(seriesId: string) {
  const { state } = useAuth()
  const on = state.status === 'signedIn' && state.user.is_admin && !isDemo(seriesId)
  const client = useQueryClient()
  const showError = useErrorToast()
  const key = monitoringKey(seriesId)
  const query = useQuery({ queryKey: key, queryFn: () => loadSeriesMonitoring(seriesId), enabled: on, retry: false })
  const data = on ? query.data : undefined

  /** Changes one flag in the cached state, so the page shows it at once. */
  const patch = (change: (m: SeriesMonitoring) => SeriesMonitoring) =>
    client.setQueryData<SeriesMonitoring>(key, (m) => (m ? change(m) : m))
  const setSeasonFlag = (id: string, monitored: boolean) =>
    patch((m) => ({ ...m, seasons: m.seasons.map((s) => (s.id === id ? { ...s, monitored } : s)) }))
  const setEpisodeFlag = (id: string, monitored: boolean) =>
    patch((m) => ({ ...m, episodes: m.episodes.map((e) => (e.id === id ? { ...e, monitored } : e)) }))

  /** Turns a season's flag over. moss changes the season flag only; the state is read again to show what moss holds. */
  const toggleSeason = async (season: SeasonMonitoring) => {
    const monitored = !season.monitored
    await client.cancelQueries({ queryKey: key })
    setSeasonFlag(season.id, monitored)
    try {
      await request<SeasonMonitoring>(`${ADMIN}/seasons/${encodeURIComponent(season.id)}`, { method: 'PATCH', body: { monitored } })
    } catch (err) {
      setSeasonFlag(season.id, season.monitored)
      showError(err, "Couldn't change the season's monitoring")
      return
    }
    await client.invalidateQueries({ queryKey: key })
  }

  /** Turns an episode's flag over, and keeps moss's answer. */
  const toggleEpisode = async (episode: EpisodeMonitoring) => {
    const monitored = !episode.monitored
    await client.cancelQueries({ queryKey: key })
    setEpisodeFlag(episode.id, monitored)
    try {
      const saved = await request<EpisodeMonitoring>(`${ADMIN}/episodes/${encodeURIComponent(episode.id)}`, { method: 'PATCH', body: { monitored } })
      setEpisodeFlag(episode.id, saved.monitored)
    } catch (err) {
      setEpisodeFlag(episode.id, episode.monitored)
      showError(err, "Couldn't change the episode's monitoring")
    }
  }

  const season = (number: number) => data?.seasons.find((s) => s.number === number)
  const episode = (seasonNumber: number, number: number) => data?.episodes.find((e) => e.season === seasonNumber && e.number === number)
  /** moss's rule: search wants an episode only when the series, its season and the episode are all monitored.
      True when the flags are not known. */
  const wanted = (seasonNumber: number, number: number) => !data || isWanted(data, seasonNumber, number)

  return { on, season, episode, wanted, toggleSeason, toggleEpisode }
}

export type Monitoring = ReturnType<typeof useSeriesMonitoring>

/** The small bookmark toggle of a season tab or an episode row: pressed and filled when monitored. The label stays the same. */
export function MonitorToggle({ what, monitored, onToggle }: { what: string; monitored: boolean; onToggle: () => void }) {
  const label = `Monitor ${what}`
  return (
    <button type="button" className="td-mon quiet" data-material="control" data-tip={label} aria-label={label} aria-pressed={monitored}
      onClick={(event) => { event.stopPropagation(); onToggle() }}>
      <BookmarkIcon />
    </button>
  )
}
