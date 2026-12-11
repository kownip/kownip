import { QueryClient, skipToken } from '@tanstack/react-query'
import { expect, test, vi } from 'vitest'
import { heroArtQuery } from '../queries/titles'
import { heroReadyQuery, readyFromSaved, savedHero } from './heroReady'
import type { Title } from './model'
import { resumeCard } from './useHomeRows'
import type { ContinueItem } from '../queries/titleCalls'

const title = { kind: 'movie', id: 'm1' } as Title

/* Persisted rows and other screens depend on these key values: change one only on purpose. */
test('hero keys', () => {
  expect(heroArtQuery(title).queryKey).toEqual(['home-hero-art', 'movie', 'm1'])
  expect(heroReadyQuery(new QueryClient(), title).queryKey).toEqual(['home-hero-ready', 'movie', 'm1'])
  expect(heroReadyQuery(new QueryClient(), undefined).queryKey).toEqual(['home-hero-ready', undefined, undefined])
})

test('a hero with no title does not run', () => {
  expect(heroReadyQuery(new QueryClient(), undefined).queryFn).toBe(skipToken)
})

test('the saved copy keeps picture addresses with no width and sizes them when it shows them', () => {
  vi.stubGlobal('innerWidth', 1440); vi.stubGlobal('devicePixelRatio', 1)
  const ready = readyFromSaved({ backdrop: '/images/movies/m1/backdrop?v=2', logo: '/images/movies/m1/logo?v=2' })
  expect(ready.art).toContain('/images/movies/m1/backdrop?v=2&w=1920')
  expect(savedHero(ready)).toMatchObject({ backdrop: '/images/movies/m1/backdrop?v=2', logo: '/images/movies/m1/logo?v=2' })
  vi.unstubAllGlobals()
})

/* A title's hero has one cache entry, so it must not depend on which row prepared it first. */
test('a resumed card and the same title from another row prepare the same hero, in either order', async () => {
  vi.stubGlobal('Image', class {
    onload: (() => void) | null = null
    onerror: (() => void) | null = null
    fetchPriority = ''
    decode() { return Promise.resolve() }
    set src(_: string) { queueMicrotask(() => this.onload?.()) }
  })
  // moss's detail sends "" for a missing tagline; the Continue watching entry leaves the field out.
  const detail = { id: 's1', title: 'Ashfall Tapes', tagline: '', overview: 'A box of tapes.', backdrop_url: '/api/v1/images/b', logo_url: '/api/v1/images/l' }
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(detail), { status: 200 })))
  const entry = {
    item_id: 'e1', kind: 'episode', series_id: 's1', season_number: 1, episode_number: 2, title: 'Ashfall Tapes', year: 2021, library_id: 'l1', genres: [],
    overview: 'A box of tapes.', backdrop_url: '/api/v1/images/b', logo_url: '/api/v1/images/l', position_ms: 1, duration_ms: 2, updated_at: '', next_episode: null, next_missing: null,
  } as ContinueItem
  const resumed = resumeCard(entry)
  const fromRow = { kind: 'series', id: 's1', title: 'Ashfall Tapes' } as Title
  const first = async (a: Title, b: Title) => {
    const client = new QueryClient()
    await client.fetchQuery(heroReadyQuery(client, a))
    await client.fetchQuery({ ...heroReadyQuery(client, b), staleTime: Infinity })
    return client.getQueryData(heroReadyQuery(client, a).queryKey)
  }
  const resumedFirst = await first(resumed, fromRow)
  const rowFirst = await first(fromRow, resumed)
  expect(resumedFirst).toEqual(rowFirst)
  expect(resumedFirst).toMatchObject({ detail: { tagline: undefined, overview: 'A box of tapes.' }, backdrop: '/api/v1/images/b', logo: '/api/v1/images/l' })
  expect(fetch).toHaveBeenCalledTimes(1) // only the row's title reads the detail
  vi.unstubAllGlobals()
})
