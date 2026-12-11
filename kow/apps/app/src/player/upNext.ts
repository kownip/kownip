// The episode after the one that plays, as moss says it with the stream, and the words for episodes the library lists
// without a file.
import type { components } from '@kow/shared'

export type NextEpisode = NonNullable<components['schemas']['NextEpisode']>
export type SkippedEpisode = components['schemas']['SkippedEpisode']
export type SeriesEpisodeItem = components['schemas']['SeriesEpisodeItem']

/** What the player needs to open the next episode: its id, and the name and line the loading screen shows. `note` says
    which episodes in between are not in the library. */
export interface NextUp { id: string; title: string; sub: string; note?: string }

/** What Previous / Next episode buttons and their hover card need. */
export interface EpisodeTarget {
  id: string
  title: string
  sub: string
  place: string
  placeLong: string
  thumbUrl?: string
}

/** `S1 E2`, or `Special 3`: as the title page writes an episode. */
export const episodeLabel = (e: { season_number: number; number: number }) => e.season_number === 0 ? `Special ${e.number}` : `S${e.season_number} E${e.number}`

/** `Season 1 · Episode 2`, or `Special 3` for specials. */
export const episodePlaceLong = (e: { season_number: number; number: number }) => e.season_number === 0 ? `Special ${e.number}` : `Season ${e.season_number} · Episode ${e.number}`

/** The label of an episode under its series: `Series · S1 E2`, or `Series · Special 3`. */
export const episodeLine = (series: string, e: { season_number: number; number: number }) => `${series} · ${episodeLabel(e)}`

function targetOf(e: { id: string; season_number: number; number: number; title: string }, series: string | undefined, thumbUrl?: string): EpisodeTarget {
  return {
    id: e.id,
    title: e.title || `Episode ${e.number}`,
    sub: series ? episodeLine(series, e) : '',
    place: episodeLabel(e),
    placeLong: episodePlaceLong(e),
    thumbUrl,
  }
}

export function targetFromNext(next: NextEpisode, series: string | undefined, thumbUrl?: string): EpisodeTarget {
  return targetOf(next, series, thumbUrl)
}

/** Finds the closest playable episodes before and after `currentId` in watch order (season, then episode number). */
export function adjacentEpisodes(items: SeriesEpisodeItem[], currentId: string, series: string | undefined): { prev?: EpisodeTarget; next?: EpisodeTarget } {
  const sorted = [...items].sort((a, b) => (a.season_number - b.season_number) || (a.number - b.number))
  const idx = sorted.findIndex((e) => e.id === currentId)
  if (idx < 0) return {}
  const playable = (e: SeriesEpisodeItem): e is SeriesEpisodeItem & { id: string } => e.availability === 'available' && e.playable && !!e.id
  let prev: EpisodeTarget | undefined
  for (let i = idx - 1; i >= 0; i--) {
    const e = sorted[i]!
    if (playable(e)) { prev = targetOf(e, series, e.thumb_url ?? e.still_url); break }
  }
  let next: EpisodeTarget | undefined
  for (let i = idx + 1; i < sorted.length; i++) {
    const e = sorted[i]!
    if (playable(e)) { next = targetOf(e, series, e.thumb_url ?? e.still_url); break }
  }
  return { prev, next }
}

/** Up to two episodes are named; more are counted, so the line stays short. */
export function notInLibrary(episodes: SkippedEpisode[]): string {
  const [a, b] = episodes.map(episodeLabel)
  return episodes.length === 1 ? `${a} is not in your library`
    : episodes.length === 2 ? `${a} and ${b} are not in your library`
      : `${episodes.length} episodes are not in your library`
}

/** The next episode to open. Without a loaded series title the line under the name stays empty. */
export function nextUpOf(next: NextEpisode, series: string | undefined): NextUp {
  const { skipped } = next
  return {
    id: next.id,
    title: next.title || `Episode ${next.number}`,
    sub: series ? episodeLine(series, next) : '',
    ...(skipped.length ? { note: `${notInLibrary(skipped)}. Up next: ${episodeLabel(next)}.` } : {}),
  }
}
