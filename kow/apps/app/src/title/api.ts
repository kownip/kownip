import { ApiError, getConfig, posterSrc, request, type components } from '@kow/shared'
import type { LoadedTitle } from './TitleDetail'

type Movie = components['schemas']['Movie']
type Series = components['schemas']['Series']
type Episode = components['schemas']['Episode']
type VideoFile = components['schemas']['VideoFile']
type SeriesEpisodes = { seasons: components['schemas']['SeriesSeasonItem'][]; items: components['schemas']['SeriesEpisodeItem'][] }
type Library = components['schemas']['Library']
type ContinueItem = components['schemas']['ContinueItem']

/* The title page's reads, all from moss. */

/** A title id is a movie or a series; moss answers 404 for the other kind. */
export async function loadTitle(id: string): Promise<LoadedTitle> {
  try {
    return { kind: 'movie', movie: await request<Movie>(`/api/v1/movies/${encodeURIComponent(id)}`) }
  } catch (err) {
    if (!(err instanceof ApiError) || err.status !== 404) throw err
    return { kind: 'series', series: await request<Series>(`/api/v1/series/${encodeURIComponent(id)}`) }
  }
}

export const loadEpisode = (id: string): Promise<Episode> => request<Episode>(`/api/v1/episodes/${encodeURIComponent(id)}`)

/** Every season and episode of a series, the ones the server does not hold included. */
export const loadSeriesEpisodes = (seriesId: string): Promise<SeriesEpisodes> =>
  request(`/api/v1/series/${encodeURIComponent(seriesId)}/episodes`)

export const loadSeriesProgress = (id: string): Promise<components['schemas']['SeriesProgress']> =>
  request(`/api/v1/series/${encodeURIComponent(id)}/progress`)

export const loadLibrary = (id: string): Promise<Library> => request<Library>(`/api/v1/libraries/${encodeURIComponent(id)}`)

export const loadContinue = (): Promise<{ items: ContinueItem[] }> => request('/api/v1/continue-watching')

/** A title to offer on another title's page: its id, name, year and the CSS background of its picture. */
export interface MoreTitle { id: string; title: string; year?: number; art: string; kind: 'movie' | 'series' }

export async function loadMore(libraryId: string): Promise<MoreTitle[]> {
  const base = getConfig().apiBase
  const { items } = await request<{ items: components['schemas']['Title'][] }>(`/api/v1/libraries/${encodeURIComponent(libraryId)}/titles?limit=24`)
  return items.map((t) => ({ id: t.id, title: t.title, year: t.year, kind: t.kind, art: t.poster_url ? `url("${posterSrc(t.poster_url, base)}") center / cover` : 'var(--surface)' }))
}

/** The files of a movie or an episode, and which of the two the item is. */
export interface ItemFiles { kind: 'movie' | 'episode'; files: VideoFile[] }

/** The files of a movie or an episode, for the player's menus and messages. The player is given an item id and not its
    kind: a movie is tried first, and an id that is not one is an episode. */
export async function loadFiles(id: string): Promise<ItemFiles> {
  const path = encodeURIComponent(id)
  try {
    // A movie's `files` is optional in the spec (an episode's is required): no list is no files.
    return { kind: 'movie', files: (await request<{ files?: VideoFile[] }>(`/api/v1/movies/${path}`)).files ?? [] }
  } catch (err) {
    if (err && typeof err === 'object' && 'status' in err && err.status === 404) return { kind: 'episode', files: (await request<Episode>(`/api/v1/episodes/${path}`)).files }
    throw err
  }
}
