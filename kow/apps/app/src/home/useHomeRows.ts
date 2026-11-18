import { useQueries, useQuery } from '@tanstack/react-query'
import { ApiError, getRow, listShortcuts, request, type components, type Shortcut, type TitleListItem, type TitlePage } from '@kow/shared'
import type { Title } from './mock'

/** The moss rows Home shows, in order: the row id is the endpoint's, the name is what the shelf says. */
export const HOME_ROWS = [
  { id: 'just_added', name: 'Just added' },
  { id: 'top_rated', name: 'Top rated' },
] as const

const ROW_LIMIT = 20

/** A hue from the title text, so a title without a poster still gets a stable colour. */
function hueOf(text: string): number {
  let h = 0
  for (const ch of text) h = (h * 31 + ch.charCodeAt(0)) % 360
  return h
}

/** A moss title as the Home card draws it. Fields moss does not have (tags, a second line) stay empty. */
export function toCard(t: TitleListItem): Title {
  const hue = hueOf(t.title)
  return {
    id: t.id,
    title: t.title,
    year: t.year ?? 0,
    kind: t.kind,
    lib: t.library_id ?? '',
    genres: t.genres,
    tags: [],
    hue,
    variant: (hue % 4) as Title['variant'],
    meta: t.genres.slice(0, 2).join(', '),
    poster: t.poster_url,
    playable: t.playable,
  }
}

export interface HomeRow {
  id: string
  name: string
  items: Title[]
  /** Where the shelf's "Browse all" card goes; a shelf without one has no such card. */
  to?: string
}

/** moss `GET /api/v1/rows/{id}`; a row that fails or is empty is left out, so Home never shows an empty shelf. */
export function useHomeRows(): { rows: HomeRow[]; ready: boolean } {
  const results = HOME_ROWS.map((row) =>
    // eslint-disable-next-line react-hooks/rules-of-hooks -- HOME_ROWS is a constant, so the hook count never changes
    useQuery({ queryKey: ['row', row.id], queryFn: () => getRow(row.id, { limit: ROW_LIMIT }, 'low'), staleTime: 60_000 }),
  )
  const rows = HOME_ROWS.flatMap((row, i) => {
    const items = results[i]?.data?.items.map(toCard) ?? []
    return items.length ? [{ ...row, items }] : []
  })
  return { rows, ready: results.every((result) => !result.isPending) }
}

/** The user's pinned shortcuts, in their order. Empty while loading or if moss fails. */
export function usePinnedShortcuts(): Shortcut[] {
  const res = useQuery({ queryKey: ['shortcuts'], queryFn: listShortcuts, staleTime: 60_000 })
  return (res.data ?? []).filter((s) => s.pinned).sort((a, b) => a.position - b.position)
}

type Library = components['schemas']['Library']
type ContinueItem = components['schemas']['ContinueItem']

/** The libraries the user may see, in moss's order. */
export function useLibraries(): Library[] {
  const res = useQuery({ queryKey: ['libraries'], queryFn: () => request<{ items: Library[] }>('/api/v1/libraries'), select: (data) => data.items, staleTime: 60_000 })
  return res.data ?? []
}

/** A shelf per library, from `GET /api/v1/libraries/{id}/titles`; an empty library has no shelf. */
export function useLibraryRows(): HomeRow[] {
  const libraries = useLibraries()
  const res = useQuery({
    queryKey: ['library-rows', libraries.map((l) => l.id)],
    enabled: libraries.length > 0,
    staleTime: 60_000,
    queryFn: () => Promise.all(libraries.map((l) =>
      request<TitlePage>(`/api/v1/libraries/${encodeURIComponent(l.id)}/titles?limit=${ROW_LIMIT}`, { priority: 'low' }).then((page) => page.items, () => []))),
  })
  return libraries.flatMap((l, i) => {
    const items = res.data?.[i]?.map(toCard) ?? []
    return items.length ? [{ id: l.id, name: l.name, items, to: `/library/${l.id}` }] : []
  })
}

/** A shelf per collection, from `GET /api/v1/collections`, filled by the row endpoint narrowed to that collection
    (the collection's own items carry no poster). A collection that fails or comes back empty is left out. */
export function useCollectionRows(): HomeRow[] {
  const res = useQuery({
    queryKey: ['collection-rows'],
    staleTime: 60_000,
    queryFn: async () => {
      const { items } = await request<{ items: components['schemas']['Collection'][] }>('/api/v1/collections?limit=6', { priority: 'low' })
      return Promise.all(items.map(async (c) => {
        const page = await getRow('just_added', { limit: ROW_LIMIT, filter: { collection_id: c.id } }, 'low').catch(() => undefined)
        return { id: c.id, name: c.name, items: (page?.items ?? []).map(toCard) }
      }))
    },
  })
  return (res.data ?? []).filter((c) => c.items.length > 0)
}

/** One continue-watching entry as a Home card. moss's entry names a movie or an episode and nothing more, so the title
    is looked up: a movie is its own card; an episode becomes its series, at that episode. */
async function resumeCard(c: ContinueItem, priority: RequestPriority): Promise<Title> {
  const pos = c.duration_ms > 0 ? Math.min(1, c.position_ms / c.duration_ms) : 0
  const minutes = Math.max(1, Math.round((c.duration_ms - c.position_ms) / 60_000))
  const resume = (label: string) => ({ label, pos, left: `${minutes} min left` })
  const base = (t: { id: string; library_id: string; title: string; year?: number; genres?: string[]; poster_url?: string }, kind: Title['kind'], still?: string) => {
    const hue = hueOf(t.title)
    const genres = t.genres ?? []
    return { id: t.id, title: t.title, year: t.year ?? 0, kind, lib: t.library_id, genres, tags: [], hue, variant: (hue % 4) as Title['variant'], meta: genres.slice(0, 2).join(', '), poster: still ?? t.poster_url, playId: c.item_id }
  }
  try {
    const movie = await request<components['schemas']['Movie']>(`/api/v1/movies/${encodeURIComponent(c.item_id)}`, { priority })
    // The row is landscape and shows where the user is, so it takes the episode's still (a movie's backdrop) over the series poster.
    return { ...base(movie, 'movie', movie.backdrop_url), resume: resume('') }
  } catch (err) {
    if (!(err instanceof ApiError) || err.status !== 404) throw err
  }
  const episode = await request<components['schemas']['Episode']>(`/api/v1/episodes/${encodeURIComponent(c.item_id)}`, { priority })
  const series = await request<components['schemas']['Series']>(`/api/v1/series/${encodeURIComponent(episode.series_id)}`, { priority })
  const season = series.seasons.find((x) => x.id === episode.season_id)?.number
  return { ...base(series, 'series', episode.thumb_url ?? series.backdrop_url), resume: resume(`${season ? `S${season} ` : ''}E${episode.number}`) }
}

/** The list determines row existence; each entry resolves independently and keeps its original position. */
export function useContinueWatching(): { items: Title[]; slots: { id: string; title?: Title; pending: boolean }[]; ready: boolean; listReady: boolean } {
  const list = useQuery({
    queryKey: ['continue-watching'], staleTime: 30_000,
    queryFn: () => request<{ items: ContinueItem[] }>('/api/v1/continue-watching?limit=10', { priority: 'high' }),
  })
  const entries = list.data?.items ?? []
  const results = useQueries({ queries: entries.map((entry, index) => ({
    queryKey: ['continue-watching-card', entry.item_id, entry.position_ms, entry.duration_ms],
    queryFn: () => resumeCard(entry, index === 0 ? 'high' : 'auto'), staleTime: 30_000,
  })) })
  const slots = entries.map((entry, index) => ({ id: entry.item_id, title: results[index]?.data, pending: results[index]?.isPending ?? true }))
  const items = slots.flatMap((slot) => slot.title ? [slot.title] : [])
  // Do not choose a later entry as hero while an earlier one is still resolving.
  const firstAvailable = slots.findIndex((slot) => slot.title || slot.pending)
  const ready = !list.isPending && (firstAvailable < 0 || !slots[firstAvailable]?.pending)
  return { items, slots, ready, listReady: !list.isPending }
}
