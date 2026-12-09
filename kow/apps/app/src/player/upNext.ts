// The episode after the one that plays, as moss says it with the stream, and the words for episodes the library lists
// without a file.
import type { components } from '@kow/shared'

export type NextEpisode = NonNullable<components['schemas']['NextEpisode']>
export type SkippedEpisode = components['schemas']['SkippedEpisode']

/** What the player needs to open the next episode: its id, and the name and line the loading screen shows. `note` says
    which episodes in between are not in the library. */
export interface NextUp { id: string; title: string; sub: string; note?: string }

/** `S1 E2`, or `Special 3`: as the title page writes an episode. */
export const episodeLabel = (e: { season_number: number; number: number }) => e.season_number === 0 ? `Special ${e.number}` : `S${e.season_number} E${e.number}`

/** The label of an episode under its series: `Series · S1 E2`, or `Series · Special 3`. */
export const episodeLine = (series: string, e: { season_number: number; number: number }) => `${series} · ${episodeLabel(e)}`

/** Up to two episodes are named; more are counted, so the line stays short. */
export function notInLibrary(episodes: SkippedEpisode[]): string {
  const [a, b] = episodes.map(episodeLabel)
  return episodes.length === 1 ? `${a} is not in your library`
    : episodes.length === 2 ? `${a} and ${b} are not in your library`
      : `${episodes.length} episodes are not in your library`
}

/** The next episode to open. Without a loaded series title the line under the name stays empty. */
export function nextUpOf(next: NextEpisode, series: string | undefined): NextUp {
  const skipped = next.skipped ?? []
  return {
    id: next.id,
    title: next.title || `Episode ${next.number}`,
    sub: series ? episodeLine(series, next) : '',
    ...(skipped.length ? { note: `${notInLibrary(skipped)}. Up next: ${episodeLabel(next)}.` } : {}),
  }
}
