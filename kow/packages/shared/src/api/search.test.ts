import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { searchCatalog, searchHitPath, settingSuggestions, type SearchHit, type SettingArea } from './search'
import { ApiError } from './request'

let calls: ReturnType<typeof vi.fn>

function answer(status: number, body: unknown) {
  calls.mockResolvedValueOnce(new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } }))
}

beforeEach(() => {
  calls = vi.fn()
  vi.stubGlobal('fetch', calls)
})

afterEach(() => {
  vi.unstubAllGlobals()
})

test('searchCatalog sends the query and filters and returns the page', async () => {
  const hit: SearchHit = {
    kind: 'movie', id: 'm1', title: 'Amélie', subtitle: '2001 · Films', year: 2001, library_id: 'l1',
    library_name: 'Films', poster_url: '/images/movies/m1/poster', tier: 'exact', matched: 'title',
  }
  answer(200, { items: [hit], next_cursor: 'abc' })
  const page = await searchCatalog({ q: 'amélie & co', kinds: ['movie', 'series'], libraryId: 'l1', limit: 5, cursor: 'c0' })
  expect(page.items).toEqual([hit])
  expect(page.next_cursor).toBe('abc')
  const url = new URL(String(calls.mock.calls.at(0)?.[0]), 'http://x')
  expect(url.pathname).toBe('/api/v1/search')
  expect(url.searchParams.get('q')).toBe('amélie & co')
  expect(url.searchParams.get('kind')).toBe('movie,series')
  expect(url.searchParams.get('library_id')).toBe('l1')
  expect(url.searchParams.get('limit')).toBe('5')
  expect(url.searchParams.get('cursor')).toBe('c0')
})

test('searchCatalog leaves out the filters it was not given', async () => {
  answer(200, { items: [], next_cursor: null })
  await searchCatalog({ q: 'bat' })
  const url = new URL(String(calls.mock.calls.at(0)?.[0]), 'http://x')
  expect([...url.searchParams.keys()]).toEqual(['q'])
})

test('searchCatalog surfaces moss errors by code', async () => {
  answer(400, { error: { code: 'invalid_query', message: 'q is required' } })
  await expect(searchCatalog({ q: ' ' })).rejects.toMatchObject({ status: 400, code: 'invalid_query' })
  answer(400, { error: { code: 'invalid_cursor', message: 'cursor is malformed' } })
  await expect(searchCatalog({ q: 'a', cursor: 'x' })).rejects.toBeInstanceOf(ApiError)
})

test('searchHitPath builds links from kind and ids', () => {
  const base = { title: 't', subtitle: '', tier: 'exact', matched: 'title' } as const
  expect(searchHitPath({ ...base, kind: 'movie', id: 'm' })).toBe('/title/m')
  expect(searchHitPath({ ...base, kind: 'series', id: 's' })).toBe('/title/s')
  expect(searchHitPath({ ...base, kind: 'episode', id: 'e', parent: { id: 's', title: 'S' } })).toBe('/title/s?episode=e')
  expect(searchHitPath({ ...base, kind: 'library', id: 'l' })).toBe('/library/l')
  expect(searchHitPath({ ...base, kind: 'setting', id: 'user.settings.playback.audio_language' })).toBe('/preferences/player?tab=audio&setting=audio-lang')
  expect(searchHitPath({ ...base, kind: 'person', id: 'x' })).toBeUndefined()
})

test('searchOnline, getTitleMetadata and adminSearch call their endpoints', async () => {
  const { searchOnline, getTitleMetadata, adminSearch } = await import('./search')
  answer(200, { items: [], providers: [{ name: 'tmdb', ok: true, cached: false, results: 0 }] })
  await searchOnline({ q: 'dune', kinds: ['movie'], year: 2021 })
  let url = new URL(String(calls.mock.calls.at(-1)?.[0]), 'http://x')
  expect(url.pathname).toBe('/api/v1/search/online')
  expect(url.searchParams.get('kind')).toBe('movie')
  expect(url.searchParams.get('year')).toBe('2021')
  answer(200, { id: 'x', kind: 'movie', provider: 'tmdb', provider_id: '1', title: 'T', genres: [], aliases: [], library_items: [] })
  await getTitleMetadata('a/b')
  expect(String(calls.mock.calls.at(-1)?.[0])).toContain('/api/v1/metadata/a%2Fb')
  answer(200, { items: [] })
  await adminSearch('users')
  url = new URL(String(calls.mock.calls.at(-1)?.[0]), 'http://x')
  expect(url.pathname).toBe('/api/v1/admin/search')
  expect(url.searchParams.get('q')).toBe('users')
})

test('recent searches are newest first, de-duplicated, capped and clearable', async () => {
  const { rememberSearch, recentSearches, clearRecentSearches, RECENT_MAX } = await import('./search')
  localStorage.clear()
  rememberSearch('dune')
  rememberSearch('Batman')
  rememberSearch('DUNE')
  expect(recentSearches()).toEqual(['DUNE', 'Batman'])
  for (let i = 0; i < 20; i++) rememberSearch(`q${i}`)
  expect(recentSearches()).toHaveLength(RECENT_MAX)
  expect(recentSearches()[0]).toBe('q19')
  clearRecentSearches()
  expect(recentSearches()).toEqual([])
})

test('posterSrc and discovery links', async () => {
  const { posterSrc } = await import('./search')
  expect(posterSrc('/images/movies/m/poster', 'http://moss')).toBe('http://moss/images/movies/m/poster')
  expect(posterSrc('https://image.tmdb.org/t/p/w185/x.jpg', 'http://moss')).toBe('https://image.tmdb.org/t/p/w185/x.jpg')
  expect(posterSrc(undefined, '')).toBeUndefined()
  expect(searchHitPath({ kind: 'movie', id: 'd', title: 't', subtitle: '', tier: 'other', matched: 'title', discovery: true })).toBe('/discover/d')
})

test('a settings hit opens its row: a user setting in preferences, a server setting in the admin portal', () => {
  const base: SearchHit = { kind: 'setting', id: '', title: 'x', subtitle: '', tier: 'other', matched: 'label' }
  expect(searchHitPath({ ...base, id: 'user.settings.playback.audio_language' })).toBe('/preferences/player?tab=audio&setting=audio-lang')
  expect(searchHitPath({ ...base, id: 'user.settings.appearance.scheme' })).toBe('/preferences/appearance?tab=theme&setting=accent')
  expect(searchHitPath({ ...base, id: 'user.settings.unknown.thing' })).toBe('/preferences')
  expect(searchHitPath({ ...base, id: 'admin.settings.playback.link_ttl' })).toBe('/admin/settings?setting=admin.settings.playback.link_ttl')
})

const AREAS: SettingArea[] = [
  { area: 'appearance', keys: [{ id: 'user.settings.appearance.scheme', key: 'scheme', label: 'Colour scheme', scope: 'user' }] },
  {
    area: 'playback',
    keys: [
      { id: 'admin.settings.playback.link_ttl', key: 'link_ttl', label: 'Playback link lifetime', scope: 'admin' },
      { id: 'user.settings.playback.audio_language', key: 'audio_language', label: 'Default audio language', scope: 'user' },
    ],
  },
  { area: 'server', keys: [{ id: 'admin.settings.server.log_level', key: 'log_level', label: 'Log level', scope: 'admin' }] },
]

test('settingSuggestions completes areas and keys in the dotted form', () => {
  expect(settingSuggestions(AREAS, 'playback')).toEqual([])
  expect(settingSuggestions(AREAS, '.')).toEqual(['appearance.', 'playback.', 'server.'])
  expect(settingSuggestions(AREAS, 'admin.')).toEqual(['admin.playback.', 'admin.server.'])
  expect(settingSuggestions(AREAS, 'user.')).toEqual(['user.appearance.', 'user.playback.'])
  expect(settingSuggestions(AREAS, 'user.pl')).toEqual(['user.playback.'])
  expect(settingSuggestions(AREAS, 'playback.')).toEqual(['playback.link_ttl', 'playback.audio_language'])
  expect(settingSuggestions(AREAS, 'playback.aud')).toEqual(['playback.audio_language'])
  expect(settingSuggestions(AREAS, 'admin.playback.')).toEqual(['admin.playback.link_ttl'])
  expect(settingSuggestions(AREAS, 'nothing.x')).toEqual([])
  expect(settingSuggestions(AREAS, '.', 2)).toHaveLength(2)
})
