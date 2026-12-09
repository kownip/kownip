import { QueryClient, skipToken } from '@tanstack/react-query'
import { expect, test, vi } from 'vitest'
import { heroArtQuery } from '../queries/titles'
import { heroReadyQuery, readyFromSaved, savedHero } from './heroReady'
import type { Title } from './model'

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
