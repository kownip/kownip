import { request } from './request'
import type { components, operations } from './schema'
import { clearStored, defineKey, readStored, writeStored } from '../storage'
import { STORAGE_KEYS } from '../storageKeys'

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

/** `retried_query` is set only when `q` found nothing and moss tried a shorter query that found `items`: that query. */
export type OnlineSearchPage = operations['searchOnline']['responses'][200]['content']['application/json']

/** Asks moss to search the metadata providers (TMDB) for `q`. moss stores what they return, so later type-ahead
    finds it too. Answers 429 `rate_limited` (with `retryAfter`) and 403 `online_search_disabled` per its policy. */
export function searchOnline({ q, kinds, year }: { q: string; kinds?: ('movie' | 'series')[]; year?: number }): Promise<OnlineSearchPage> {
  const params = new URLSearchParams({ q })
  if (kinds?.length) params.set('kind', kinds.join(','))
  if (year) params.set('year', String(year))
  return request<OnlineSearchPage>(`/api/v1/search/online?${params}`)
}

export const getTitleMetadata = (id: string) => request<TitleMetadata>(`/api/v1/metadata/${encodeURIComponent(id)}`)

/** One key of a settings area, as `GET /api/v1/search/areas` lists it. The pinned spec does not have this route
    yet; replace these types with `components['schemas']` when the pin moves. */
export interface SettingAreaKey { id: string; key: string; label: string; scope: 'user' | 'admin' }
export interface SettingArea { area: string; keys: SettingAreaKey[] }

/** The settings areas and keys the signed-in user may search, for suggestions. */
export const listSettingAreas = () => request<{ items: SettingArea[] }>('/api/v1/search/areas')

/** Completions for a query typed in the dotted form (`playback.`, `user.play`). A bare `.`, `user.` or `admin.`
    suggests areas; `<area>.` and `<area>.<start>` suggest keys of that area (`playback.audio_language`). Nothing
    for a query without a dot. At most `max`. */
export function settingSuggestions(areas: SettingArea[], query: string, max = 5): string[] {
  const q = query.trim().toLowerCase()
  if (!q.includes('.')) return []
  const parts = q.split('.')
  let scope: 'user' | 'admin' | undefined
  if (parts.length > 1 && (parts[0] === 'user' || parts[0] === 'admin')) scope = parts.shift() as 'user' | 'admin'
  if (parts[0] === 'settings' && parts.length > 1) parts.shift()
  const [area = '', ...rest] = parts
  const start = rest.join(' ').trim()
  const inScope = (k: SettingAreaKey) => !scope || k.scope === scope
  const prefix = scope ? `${scope}.` : ''
  if (parts.length === 1 || area === '') {
    // Still typing the area (`.`, `user.`, `admin.` or `user.play`).
    return areas.filter((a) => a.area.startsWith(area) && a.keys.some(inScope)).map((a) => `${prefix}${a.area}.`).slice(0, max)
  }
  const found = areas.find((a) => a.area === area) ?? areas.find((a) => a.area.startsWith(area))
  if (!found) return []
  const words = start.split(/\s+/).filter(Boolean)
  return found.keys
    .filter(inScope)
    .filter((k) => words.every((w) => k.key.replace(/_/g, ' ').split(' ').some((x) => x.startsWith(w)) || k.label.toLowerCase().includes(w)))
    .map((k) => `${prefix}${found.area}.${k.key}`)
    .slice(0, max)
}

export const adminSearch = (q: string, limit = 5) =>
  request<{ items: AdminSearchHit[] }>(`/api/v1/admin/search?${new URLSearchParams({ q, limit: String(limit) })}`)

/** Recent searches stay in this browser (moss decision Q24): newest first, de-duplicated, capped. */
export const RECENT_MAX = 8
const RECENT = defineKey<string[]>(STORAGE_KEYS.recentSearches, [], (raw) =>
  Array.isArray(raw) ? raw.filter((x): x is string => typeof x === 'string').slice(0, RECENT_MAX) : undefined)

export const recentSearches = (): string[] => readStored(RECENT)

export function rememberSearch(q: string): string[] {
  const query = q.trim()
  if (!query) return recentSearches()
  const next = [query, ...recentSearches().filter((r) => r.toLowerCase() !== query.toLowerCase())].slice(0, RECENT_MAX)
  writeStored(RECENT, next)
  return next
}

export function clearRecentSearches() {
  clearStored(RECENT)
}

/** Where each user setting is edited: the preferences section, its tab and the row to highlight. */
const USER_SETTING_ROWS: Record<string, string> = {
  'user.settings.playback.audio_language': '/preferences/player?tab=audio&setting=audio-lang',
  'user.settings.playback.subtitle_language': '/preferences/player?tab=subtitles&setting=sub-lang',
  'user.settings.playback.autoplay_next_episode': '/preferences/player?tab=video&setting=autoplay-next',
  'user.settings.subtitles.style': '/preferences/player?tab=subtitles&setting=sub-style',
  'user.settings.appearance.scheme': '/preferences/appearance?tab=theme&setting=accent',
}

/** Where a settings hit opens. A server setting (`admin.settings.*`) opens the admin settings page, which finds
    its tab and row from `setting`. A user setting opens its preferences row; one this client has no row for
    opens the preferences page. */
export function settingHitPath(id: string): string {
  if (id.startsWith('admin.')) return `/admin/settings?${new URLSearchParams({ setting: id })}`
  return USER_SETTING_ROWS[id] ?? '/preferences'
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
      return settingHitPath(hit.id)
    default:
      return undefined
  }
}
