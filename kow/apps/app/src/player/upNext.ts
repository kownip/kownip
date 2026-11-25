// The episode after the one that plays, for the Up Next prompt outside a Lounge Room. (In a room, moss picks it.)
import { ApiError, request, type components } from '@kow/shared'
import { loadEpisode, loadSeriesEpisodes } from '../title/api'

type EpisodeItem = components['schemas']['SeriesEpisodeItem']

/** What the player needs to open the next episode: its id, and the name and line the loading screen shows. */
export interface NextUp { id: string; title: string; sub: string }

/** The label of an episode under its series: `Series · S1 E2`, or `Series · Special 3`. Same form as the title page. */
export const episodeLine = (series: string, season: number, episode: number) =>
  `${series} · ${season === 0 ? `Special ${episode}` : `S${season} E${episode}`}`

/** The episode that follows `current` and has a file. Same order as moss: the next number in the same season, else the
    first episode of the next season up. Specials (season 0) come before season 1, so the last episode of a series has
    no next one. */
export function pickNext(items: EpisodeItem[], current: { season: number; number: number }): EpisodeItem | undefined {
  const later = items.filter((e) => e.id && e.playable
    && (e.season_number > current.season || (e.season_number === current.season && e.number > current.number)))
  return later.sort((a, b) => a.season_number - b.season_number || a.number - b.number)[0]
}

/** The episode after item `id`; null for a movie or the last episode. */
export async function findNext(id: string): Promise<NextUp | null> {
  let episode: components['schemas']['Episode']
  try {
    episode = await loadEpisode(id)
  } catch (err) {
    if (err instanceof ApiError && err.status === 404) return null // a movie
    throw err
  }
  const [list, series] = await Promise.all([
    loadSeriesEpisodes(episode.series_id),
    request<components['schemas']['Series']>(`/api/v1/series/${encodeURIComponent(episode.series_id)}`),
  ])
  const season = list.items.find((e) => e.id === id)?.season_number
  if (season === undefined) return null
  const next = pickNext(list.items, { season, number: episode.number })
  if (!next?.id) return null
  return { id: next.id, title: next.title || `Episode ${next.number}`, sub: episodeLine(series.title, next.season_number, next.number) }
}
