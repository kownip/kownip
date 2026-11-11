import { getConfig, posterSrc, request, type components } from '@kow/shared'
import { demoContinue, demoEpisode, demoEpisodes, demoFile, demoLibrary, demoMore, demoSeriesProgress, isDemo } from './demo'

type Episode = components['schemas']['Episode']
type VideoFile = components['schemas']['VideoFile']
type EpisodeListItem = components['schemas']['EpisodeListItem'] & { files?: VideoFile[] }
type Library = components['schemas']['Library']
type ContinueItem = components['schemas']['ContinueItem']

/* The title page's reads. An id from the Home mock is answered from `demo.ts`; anything else asks moss. */

export const loadEpisode = (id: string): Promise<Episode> => (isDemo(id) ? Promise.resolve(demoEpisode(id)) : request<Episode>(`/api/v1/episodes/${encodeURIComponent(id)}`))

export const loadEpisodes = (seasonId: string): Promise<{ items: EpisodeListItem[] }> =>
  isDemo(seasonId) ? Promise.resolve({ items: demoEpisodes(seasonId) }) : request(`/api/v1/seasons/${encodeURIComponent(seasonId)}/episodes`)

export const loadSeriesProgress = (id: string): Promise<components['schemas']['SeriesProgress']> =>
  isDemo(id) ? Promise.resolve(demoSeriesProgress(id)) : request(`/api/v1/series/${encodeURIComponent(id)}/progress`)

export const loadLibrary = (id: string, demo: boolean): Promise<Library> => (demo ? Promise.resolve(demoLibrary(id)) : request<Library>(`/api/v1/libraries/${encodeURIComponent(id)}`))

export const loadContinue = (seriesId: string): Promise<{ items: ContinueItem[] }> =>
  isDemo(seriesId) ? Promise.resolve(demoContinue(seriesId)) : request('/api/v1/continue-watching')

/** A title to offer on another title's page: its id, name, year and the CSS background of its picture. */
export interface MoreTitle { id: string; title: string; year?: number; art: string; kind: 'movie' | 'series' }

export async function loadMore(libraryId: string, demo: boolean): Promise<MoreTitle[]> {
  if (demo) return demoMore(libraryId)
  const base = getConfig().apiBase
  const { items } = await request<{ items: components['schemas']['Title'][] }>(`/api/v1/libraries/${encodeURIComponent(libraryId)}/titles?limit=24`)
  return items.map((t) => ({ id: t.id, title: t.title, year: t.year, kind: t.kind, art: t.poster_url ? `url("${posterSrc(t.poster_url, base)}") center / cover` : 'var(--surface)' }))
}

/** The files of a movie or an episode, for the player's menus. The player is given an item id and not its kind: a movie is
    tried first, and an id that is not one is an episode. */
export async function loadFiles(id: string): Promise<VideoFile[]> {
  if (isDemo(id)) return [demoFile]
  const path = encodeURIComponent(id)
  try {
    return (await request<{ files: VideoFile[] }>(`/api/v1/movies/${path}`)).files
  } catch (err) {
    if (err && typeof err === 'object' && 'status' in err && err.status === 404) return (await request<Episode>(`/api/v1/episodes/${path}`)).files
    throw err
  }
}
