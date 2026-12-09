import { useState } from 'react'
import { useQueries, useQuery } from '@tanstack/react-query'
import { librariesQuery, type components } from '@kow/shared'
import type { Title } from './model'
import { readHomeCopy } from './homeCopy'
import { loadLibraryTitles, type Library } from '../queries/libraries'
import { homeCollectionsQuery, loadRow } from '../queries/rows'
import { continueQuery } from '../queries/titles'
import { loadItem, loadSeries, type ContinueItem } from '../queries/titleCalls'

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

/** A moss title as the Home card draws it. The second line is its first two genres. */
export function toCard(t: components['schemas']['Title']): Title {
  const hue = hueOf(t.title)
  return {
    id: t.id,
    title: t.title,
    year: t.year ?? 0,
    kind: t.kind,
    genres: t.genres,
    hue,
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

const combineRows = (results: { data: Title[] | undefined; isPending: boolean }[]): { rows: HomeRow[]; ready: boolean } => ({
  rows: HOME_ROWS.flatMap((row, i) => {
    const items = results[i]?.data ?? []
    return items.length ? [{ ...row, items }] : []
  }),
  ready: results.every((result) => !result.isPending),
})

/** moss `GET /api/v1/rows/{id}`; a row that fails or is empty is left out, so Home never shows an empty shelf. The saved
    copy of the scope's first cards paints at once and is loaded again in the background. */
export function useHomeRows(scope: string): { rows: HomeRow[]; ready: boolean } {
  return useQueries({
    queries: HOME_ROWS.map((row) => ({
      queryKey: ['row', row.id],
      queryFn: async () => (await loadRow(row.id, { limit: ROW_LIMIT }, 'low')).items.map(toCard),
      initialData: () => readHomeCopy(scope)?.fixed[row.id],
      initialDataUpdatedAt: 0,
      staleTime: 60_000,
    })),
    combine: combineRows,
  })
}

/** The libraries the user may see, in moss's order. */
export function useLibraries(): Library[] {
  const res = useQuery({ ...librariesQuery(), select: (data) => data.items, staleTime: 60_000 })
  return res.data ?? []
}

export interface DeferredRow { id: string; name: string; kind: 'library' | 'collection'; to?: string }

/** The key of a deferred shelf's titles. */
export const DEFERRED_ROW_KEY = ['home-deferred-row'] as const
export const deferredRowKey = (scope: string, row: Pick<DeferredRow, 'kind' | 'id'>) => [...DEFERRED_ROW_KEY, scope, row.kind, row.id] as const

/** The shelves Home draws after the fixed rows: the collections, then the libraries. */
export const shelvesOf = (collections: { id: string; name: string }[], libraries: { id: string; name: string }[]): DeferredRow[] => [
  ...collections.map((c): DeferredRow => ({ id: c.id, name: c.name, kind: 'collection' })),
  ...libraries.map((l): DeferredRow => ({ id: l.id, name: l.name, kind: 'library', to: `/library/${l.id}` })),
]

/** Discover shelves without fetching each shelf's titles until it approaches the viewport. Until moss has answered
    for the libraries and the collections, the saved copy's shelves stand in; its first answer replaces them. */
export function useDeferredRows(scope: string): DeferredRow[] {
  const libraries = useQuery({ ...librariesQuery(), select: (data) => data.items, staleTime: 60_000 })
  const collections = useQuery(homeCollectionsQuery())
  const [saved] = useState(() => readHomeCopy(scope)?.shelves)
  if (saved && (libraries.isPending || collections.isPending)) return saved
  return shelvesOf(collections.data?.items ?? [], libraries.data ?? [])
}

export async function fetchDeferredRow(row: DeferredRow, priority: RequestPriority): Promise<Title[]> {
  const page = row.kind === 'library'
    ? await loadLibraryTitles(row.id, { limit: ROW_LIMIT }, priority)
    : await loadRow('just_added', { limit: ROW_LIMIT, collection_id: row.id }, priority)
  return page.items.slice(0, 8).map(toCard)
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
    return { id: t.id, title: t.title, year: t.year ?? 0, kind, genres, hue, meta: genres.slice(0, 2).join(', '), poster: still ?? t.poster_url, playId: c.item_id }
  }
  const item = await loadItem(c.item_id, priority)
  // The row is landscape and shows where the user is, so it takes the episode's still (a movie's backdrop) over the series poster.
  if (item.kind === 'movie') return { ...base(item.movie, 'movie', item.movie.backdrop_url), resume: resume('') }
  const { episode } = item
  const series = await loadSeries(episode.series_id, priority)
  const season = series.seasons.find((x) => x.id === episode.season_id)?.number
  return { ...base(series, 'series', episode.thumb_url ?? series.backdrop_url), resume: resume(`${season ? `S${season} ` : ''}E${episode.number}`) }
}

export const CONTINUE_CARD_KEY = 'continue-watching-card'
export const continueCardKey = (entry: ContinueItem) => [CONTINUE_CARD_KEY, entry.item_id, entry.position_ms, entry.duration_ms] as const

type Slot = { id: string; title?: Title; pending: boolean }

/** The list determines row existence; each entry resolves independently and keeps its original position. Until moss has
    answered for the whole list and every card, the cards of the saved copy stand in (marked `saved`); the answer then
    replaces them all at once, so a finished or removed entry leaves without a card flashing in its place. */
export function useContinueWatching(scope: string): { items: Title[]; slots: Slot[]; ready: boolean; listReady: boolean } {
  const [saved] = useState(() => readHomeCopy(scope)?.continue?.map((t): Title => ({ ...t, saved: true })))
  const list = useQuery(continueQuery())
  const entries = list.data?.items ?? []
  const results = useQueries({ queries: entries.map((entry, index) => ({
    queryKey: continueCardKey(entry),
    queryFn: () => resumeCard(entry, index === 0 ? 'high' : 'auto'),
  })) })
  const slots = entries.map((entry, index) => ({ id: entry.item_id, title: results[index]?.data, pending: results[index]?.isPending ?? true }))
  const items = slots.flatMap((slot) => slot.title ? [slot.title] : [])
  // Do not choose a later entry as hero while an earlier one is still resolving.
  const firstAvailable = slots.findIndex((slot) => slot.title || slot.pending)
  const ready = !list.isPending && (firstAvailable < 0 || !slots[firstAvailable]?.pending)
  if (saved && (list.isPending || slots.some((slot) => slot.pending))) return { items: saved, slots: saved.map((t) => ({ id: t.playId ?? t.id, title: t, pending: false })), ready: true, listReady: true }
  return { items, slots, ready, listReady: !list.isPending }
}
