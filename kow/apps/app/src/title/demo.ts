import type { components } from '@kow/shared'
import { art, byId, libraries, titles, type Title } from '../home/mock'
import type { LoadedTitle } from './TitleDetail'

/** The Home page runs on invented titles (`home/mock.ts`) until moss provides them. Opening one from Home shows
    this page on invented seasons, episodes, progress and files, so the design can be seen end to end. Nothing here
    is sent to or read from moss. */

type Movie = components['schemas']['Movie']
type Series = components['schemas']['Series']
type Season = components['schemas']['Season']
type EpisodeListItem = components['schemas']['SeriesEpisodeItem'] & { id: string; files: VideoFile[] }
type Episode = components['schemas']['Episode']
type Progress = components['schemas']['Progress']
type VideoFile = components['schemas']['VideoFile']

/** Thrown in place of a request to moss that an invented title cannot make: playing, saving progress. */
export class DemoError extends Error {}

/** Ids from the Home mock are `t1`, `t2`, ...; a season is `t1-s2`, an episode `t1-s2-e4`. */
export const isDemo = (id: string) => /^t\d+(-s\d+(-e\d+)?)?$/.test(id)

const OVERVIEW = 'A quiet harvest turns tense when an old debt is called in, and everyone in the valley has to decide whose side they are on before the first frost.'
const NAMES = ['The Gleaning', 'Windfall', 'Pressing Season', 'The Pressing', 'Lees', 'Graft', 'Cold Store', 'Last of the Year', 'Thaw', 'Bud Break']
const MIN = 54
const FILE: VideoFile = {
  id: 'demo-file', container: 'mkv', duration_ms: MIN * 60_000, size: 2_400_000_000, playable: true,
  tracks: [
    { type: 'video', number: 0, codec: 'h264', width: 1920, height: 1080, default: true, forced: false },
    { type: 'audio', number: 1, codec: 'ac3', channels: 6, language: 'en', default: true, forced: false },
    { type: 'subtitle', number: 2, codec: 'subrip', language: 'en', default: false, forced: false },
    { type: 'subtitle', number: 3, codec: 'subrip', language: 'es', default: false, forced: false },
  ],
}

/** The demo's one file, for the player's menus. */
export const demoFile = FILE

const seasonCount = (t: Title) => Number(/(\d+) season/.exec(t.meta)?.[1] ?? 1)
const movieMinutes = (t: Title) => { const m = /(?:(\d+)h)?\s*(?:(\d+)m)?/.exec(t.meta); return Number(m?.[1] ?? 0) * 60 + Number(m?.[2] ?? 0) || 100 }
const resumeEpisode = (t: Title) => { const m = /S(\d+) E(\d+)/.exec(t.resume?.label ?? ''); return m ? { s: Number(m[1]), e: Number(m[2]) } : undefined }

const base = (t: Title) => ({
  id: t.id, library_id: t.lib, title: t.title, original_title: t.title, original_language: 'en', year: t.year, status: t.kind === 'series' ? 'Continuing' : 'Released',
  overview: OVERVIEW, tagline: 'Every harvest has a price.', homepage: '', content_rating: 'TV-MA', adult: false, ratings: [{ source: 'demo', value: 8.1, votes: 1 }],
  genres: t.genres, keywords: [], production_companies: [], production_countries: [], spoken_languages: [], match_status: 'matched', external_ids: {}, added_at: '',
})

export function demoTitle(id: string): (LoadedTitle & { art: string }) | undefined {
  const t = byId[id]
  if (!t) return undefined
  const picture = art(t, true)
  if (t.kind === 'movie') return { kind: 'movie', movie: { ...base(t), release_date: '2025-04-18', runtime_s: movieMinutes(t) * 60, collection_name: '', production_companies: ['Valley Light Pictures'], production_countries: ['United States'], spoken_languages: ['en'], keywords: ['harvest', 'debt', 'small town'], files: [FILE] } as Movie, art: picture }
  const seasons: Season[] = Array.from({ length: seasonCount(t) }, (_, i) => ({ id: `${t.id}-s${i + 1}`, series_id: t.id, number: i + 1, title: '', overview: '', air_date: '', added_at: '', updated_at: '' }))
  return { kind: 'series', series: { ...base(t), first_air_date: '', networks: [], seasons } as Series, art: picture }
}

const episode = (seasonId: string, n: number): EpisodeListItem => ({
  id: `${seasonId}-e${n}`, season_id: seasonId, series_id: seasonId.split('-')[0]!, season_number: Number(seasonId.split('-s')[1]), number: n, title: NAMES[(n - 1) % NAMES.length]!, overview: OVERVIEW,
  air_date: '2024-03-14', runtime_s: (MIN + n) * 60, match_status: 'matched', availability: 'available', playable: true, files: [FILE], added_at: '',
})

export const demoEpisodes = (seasonId: string): EpisodeListItem[] => Array.from({ length: 10 }, (_, i) => episode(seasonId, i + 1))

/** The invented series' seasons and episodes, as the series episodes endpoint answers. */
export function demoSeriesEpisodes(id: string): { seasons: components['schemas']['SeriesSeasonItem'][]; items: EpisodeListItem[] } {
  const title = byId[id]
  const count = title ? seasonCount(title) : 0
  const seasons = Array.from({ length: count }, (_, i) => ({ id: `${id}-s${i + 1}`, number: i + 1, title: '', episode_count: 10, available_count: 10 }))
  return { seasons, items: seasons.flatMap((s) => demoEpisodes(s.id)) }
}

export function demoEpisode(id: string): Episode {
  const [t, s] = id.split('-') as [string, string]
  return { ...episode(`${t}-${s}`, Number(id.split('-e')[1])), library_id: byId[t]?.lib ?? '', absolute_number: 1, external_ids: {}, metadata_updated_at: '', files: [FILE] } as Episode
}

/** What the viewer has watched: every episode before the resume point, and the resume point part way. */
export function demoProgress(id: string): Progress | null {
  const [tid, s, e] = id.split('-')
  const t = byId[tid ?? '']
  if (!t?.resume) return null
  const done = (ms: number, watched: boolean, pos = ms): Progress => ({ item_id: id, position_ms: pos, duration_ms: ms, watched, updated_at: '' })
  if (t.kind === 'movie') return done(movieMinutes(t) * 60_000, false, Math.round(movieMinutes(t) * 60_000 * t.resume.pos))
  const at = resumeEpisode(t)
  const total = (MIN + Number(e?.slice(1))) * 60_000
  if (!at || !s || !e) return null
  const here = Number(s.slice(1)) * 100 + Number(e.slice(1)), mark = at.s * 100 + at.e
  if (here < mark) return done(total, true)
  return here === mark ? done(total, false, Math.round(total * t.resume.pos)) : null
}

/** Progress for all invented episodes, matching the series progress endpoint. */
export function demoSeriesProgress(id: string): components['schemas']['SeriesProgress'] {
  const title = byId[id]
  if (!title) return { items: [] }
  const items = Array.from({ length: seasonCount(title) }, (_, i) => demoEpisodes(`${id}-s${i + 1}`)).flat()
    .flatMap((ep) => {
      const progress = demoProgress(ep.id)
      return progress ? [{ episode_id: ep.id, position_ms: progress.position_ms, duration_ms: progress.duration_ms, watched: progress.watched }] : []
    })
  return { items }
}

/** The other invented titles in the same invented library. */
export const demoMore = (libraryId: string) => titles.filter((t) => t.lib === libraryId).map((t) => ({ id: t.id, title: t.title, year: t.year, kind: t.kind, art: art(t) }))
export const demoLibrary = (id: string) => ({ id, name: libraries.find((l) => l.id === id)?.name ?? 'Library' }) as components['schemas']['Library']
export const demoContinue = (tid: string) => {
  const at = resumeEpisode(byId[tid]!)
  return at ? { items: [{ item_id: `${tid}-s${at.s}-e${at.e}`, kind: 'episode' as const, series_id: tid, season_number: at.s, episode_number: at.e, title: '', year: 0, position_ms: 0, duration_ms: 0, updated_at: '', next_episode: { id: `${tid}-s${at.s}-e${at.e}`, series_id: tid, season_id: `${tid}-s${at.s}`, season_number: at.s, number: at.e, title: '' } }] } : { items: [] }
}
