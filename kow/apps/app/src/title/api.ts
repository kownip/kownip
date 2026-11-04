import { getConfig, posterSrc, request, type components } from '@kow/shared'
import { demoContinue, demoEpisode, demoEpisodes, demoLibrary, demoMore, isDemo } from './demo'

type Episode = components['schemas']['Episode']
type EpisodeListItem = components['schemas']['EpisodeListItem']
type Library = components['schemas']['Library']
type ContinueItem = components['schemas']['ContinueItem']

/* The title page's reads. An id from the Home mock is answered from `demo.ts`; anything else asks moss. */

export const loadEpisode = (id: string): Promise<Episode> => (isDemo(id) ? Promise.resolve(demoEpisode(id)) : request<Episode>(`/api/v1/episodes/${encodeURIComponent(id)}`))

export const loadEpisodes = (seasonId: string): Promise<{ items: EpisodeListItem[] }> =>
  isDemo(seasonId) ? Promise.resolve({ items: demoEpisodes(seasonId) }) : request(`/api/v1/seasons/${encodeURIComponent(seasonId)}/episodes`)

export const loadLibrary = (id: string, demo: boolean): Promise<Library> => (demo ? Promise.resolve(demoLibrary(id)) : request<Library>(`/api/v1/libraries/${encodeURIComponent(id)}`))

export const loadContinue = (seriesId: string): Promise<{ items: ContinueItem[] }> =>
  isDemo(seriesId) ? Promise.resolve(demoContinue(seriesId)) : request('/api/v1/continue-watching')

/** A title to offer on another title's page: its id, name, year and the CSS background of its picture. */
export interface MoreTitle { id: string; title: string; year?: number; art: string }

export async function loadMore(libraryId: string, demo: boolean): Promise<MoreTitle[]> {
  if (demo) return demoMore(libraryId)
  const base = getConfig().apiBase
  const { items } = await request<{ items: components['schemas']['Title'][] }>(`/api/v1/libraries/${encodeURIComponent(libraryId)}/titles?limit=24`)
  return items.map((t) => ({ id: t.id, title: t.title, year: t.year, art: t.poster_url ? `url("${posterSrc(t.poster_url, base)}") center / cover` : 'var(--surface)' }))
}
