import { request } from './request'
import type { components } from './schema'

/* moss search (spec 0.27.0, moss docs/search.md); the shapes come from the pinned spec. */

/** The kinds moss searches today. moss may add more; a client skips hits of kinds it does not know. */
export type SearchKind = 'movie' | 'series' | 'episode' | 'library' | 'setting'

export type SearchHit = components['schemas']['SearchHit']
/** How the query matched: the whole title, its start, the start of each word, or another field. */
export type SearchTier = SearchHit['tier']
export type SearchSegment = components['schemas']['SnippetSegment']
export type ProviderStatus = components['schemas']['ProviderStatus']
export type TitleMetadata = components['schemas']['TitleMetadata']
export type AdminSearchHit = components['schemas']['AdminSearchHit']
export type UserSetting = components['schemas']['UserSetting']

export interface SearchPage {
  items: SearchHit[]
  next_cursor: string | null
}

export interface SearchParams {
  q: string
  kinds?: SearchKind[]
  libraryId?: string
  /** 1 to 50; moss defaults to 20. */
  limit?: number
  cursor?: string
}

/** One page of search hits, best first. moss filters them to what the signed-in user may see. */
export function searchCatalog({ q, kinds, libraryId, limit, cursor }: SearchParams): Promise<SearchPage> {
  const params = new URLSearchParams({ q })
  if (kinds?.length) params.set('kind', kinds.join(','))
  if (libraryId) params.set('library_id', libraryId)
  if (limit) params.set('limit', String(limit))
  if (cursor) params.set('cursor', cursor)
  return request<SearchPage>(`/api/v1/search?${params}`)
}

/** A poster URL a page can load: moss paths get the API base, provider URLs (discovery hits) stay as they are. */
export function posterSrc(url: string | undefined, apiBase: string): string | undefined {
  if (!url) return undefined
  return /^https?:\/\//.test(url) ? url : `${apiBase}${url}`
}

export interface OnlineSearchPage {
  items: SearchHit[]
  providers: ProviderStatus[]
}

/** Asks moss to search the metadata providers (TMDB) for `q`. moss stores what they return, so later type-ahead
    finds it too. Answers 429 `rate_limited` (with `retryAfter`) and 403 `online_search_disabled` per its policy. */
export function searchOnline({ q, kinds, year }: { q: string; kinds?: ('movie' | 'series')[]; year?: number }): Promise<OnlineSearchPage> {
  const params = new URLSearchParams({ q })
  if (kinds?.length) params.set('kind', kinds.join(','))
  if (year) params.set('year', String(year))
  return request<OnlineSearchPage>(`/api/v1/search/online?${params}`)
}

export const getTitleMetadata = (id: string) => request<TitleMetadata>(`/api/v1/metadata/${encodeURIComponent(id)}`)

export const adminSearch = (q: string, limit = 5) =>
  request<{ items: AdminSearchHit[] }>(`/api/v1/admin/search?${new URLSearchParams({ q, limit: String(limit) })}`)

/** Recent searches stay in this browser (moss decision Q24): newest first, de-duplicated, capped. */
const RECENT_KEY = 'kow.recentSearches'
export const RECENT_MAX = 8

export function recentSearches(): string[] {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(RECENT_KEY) ?? '[]')
    return Array.isArray(raw) ? raw.filter((x): x is string => typeof x === 'string').slice(0, RECENT_MAX) : []
  } catch {
    return []
  }
}

export function rememberSearch(q: string): string[] {
  const query = q.trim()
  if (!query) return recentSearches()
  const next = [query, ...recentSearches().filter((r) => r.toLowerCase() !== query.toLowerCase())].slice(0, RECENT_MAX)
  localStorage.setItem(RECENT_KEY, JSON.stringify(next))
  return next
}

export function clearRecentSearches() {
  localStorage.removeItem(RECENT_KEY)
}

/** Where a hit opens in the client, built from its kind and ids (moss returns no URLs). Undefined for a kind
    this client does not know. */
export function searchHitPath(hit: SearchHit): string | undefined {
  if (hit.discovery) return `/discover/${hit.id}`
  switch (hit.kind) {
    case 'movie':
    case 'series':
      return `/title/${hit.id}`
    case 'episode':
      return hit.parent ? `/title/${hit.parent.id}?episode=${hit.id}` : undefined
    case 'library':
      return `/library/${hit.id}`
    case 'setting':
      return `/preferences`
    default:
      return undefined
  }
}
