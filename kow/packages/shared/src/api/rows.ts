import { request } from './request'
import type { components } from './schema'

/* moss rows, titles and shortcuts (spec 0.30.0); the shapes come from the pinned spec. */

export type RowTemplate = components['schemas']['RowTemplate']
export type TitleSort = components['parameters']['TitleSort']
export type TitleListItem = components['schemas']['Title']
export type TitlePage = components['schemas']['TitlePage']
export type Shortcut = components['schemas']['Shortcut']
export type ShortcutFilter = components['schemas']['ShortcutFilter']

export interface TitleQuery {
  /** 1 to 50. */
  limit?: number
  cursor?: string
  sort?: TitleSort
  /** A flat AND of these, as on a shortcut. */
  filter?: ShortcutFilter
  /** Also list monitored titles that have no file yet (`available` is false on them). A library page sets it; Home leaves it off. */
  requested?: boolean
}

function queryString({ limit, cursor, sort, filter, requested }: TitleQuery): string {
  const params = new URLSearchParams()
  if (limit) params.set('limit', String(limit))
  if (cursor) params.set('cursor', cursor)
  if (sort) params.set('sort', sort)
  if (requested) params.set('requested', 'true')
  if (filter?.kind) params.set('kind', filter.kind)
  for (const id of filter?.library_id ?? []) params.append('library_id', id)
  if (filter?.tag) params.set('tag', filter.tag)
  if (filter?.genre) params.set('genre', filter.genre)
  if (filter?.year) params.set('year', String(filter.year))
  if (filter?.collection_id) params.set('collection_id', filter.collection_id)
  const text = params.toString()
  return text ? `?${text}` : ''
}

/** The rows moss offers (`just_added`, `top_rated`), each with its title and fixed sort. */
export async function listRows(): Promise<RowTemplate[]> {
  return (await request<{ items: RowTemplate[] }>('/api/v1/rows')).items
}

/** One page of a row. `filter` narrows it, so a shortcut plus a row is an intersection, not a stored collection.
    A row's sort is fixed: leave `sort` out. */
export function getRow(id: string, query: TitleQuery = {}, priority?: RequestPriority): Promise<TitlePage> {
  return request<TitlePage>(`/api/v1/rows/${encodeURIComponent(id)}${queryString({ ...query, sort: undefined })}`, { priority })
}

/** Titles across every library the user may see, in any of moss's sorts. */
export function listAllTitles(query: TitleQuery = {}): Promise<TitlePage> {
  return request<TitlePage>(`/api/v1/titles${queryString(query)}`)
}

/** The signed-in user's shortcuts, in their own order. */
export async function listShortcuts(): Promise<Shortcut[]> {
  return (await request<{ items: Shortcut[] }>('/api/v1/me/shortcuts')).items
}
