import { QueryClient, skipToken } from '@tanstack/react-query'
import { expect, test, vi } from 'vitest'
import { loadTitle } from './titleCalls'
import { prefetchTitle } from '../title/prefetch'
import { continueKeys, itemAudioKeys, itemSubtitleKeys, episodeKeys, episodeQuery, progressKeys, progressQuery, seriesEpisodesKeys, seriesProgressKeys, titleKeys, titleQuery } from './titles'

vi.mock('./titleCalls', () => ({ loadTitle: vi.fn(async (id: string) => ({ kind: 'movie', movie: { id, title: 'Dune' } })) }))

/* Persisted rows and other screens depend on these key values: change one only on purpose. */
test('title keys', () => {
  expect(titleKeys.all).toEqual(['title'])
  expect(titleKeys.one('m1')).toEqual(['title', 'm1'])
  expect(progressKeys.item('e1')).toEqual(['progress', 'e1'])
  expect(seriesProgressKeys.series('s1')).toEqual(['series-progress', 's1'])
  expect(seriesEpisodesKeys.series('s1')).toEqual(['series-episodes', 's1'])
  expect(episodeKeys.one('e1')).toEqual(['episode', 'e1'])
  expect(continueKeys.all).toEqual(['continue-watching'])
  expect(continueKeys.series('s1')).toEqual(['continue-watching', 's1'])
})

test('a query without an id keeps its key and does not run', () => {
  expect(progressQuery(undefined).queryKey).toEqual(['progress', undefined])
  expect(episodeQuery(undefined).queryFn).toBe(skipToken)
})

test('hovering a card warms the entry that the title page reads', async () => {
  const client = new QueryClient()
  await prefetchTitle(client, 'm1')
  expect(client.getQueryData(titleQuery('m1').queryKey)).toEqual({ kind: 'movie', movie: { id: 'm1', title: 'Dune' } })
  await client.fetchQuery({ ...titleQuery('m1'), staleTime: 60_000 })
  expect(loadTitle).toHaveBeenCalledTimes(1)
})

test('playback choice keys', () => {
  expect(itemSubtitleKeys.one('e1')).toEqual(['item-subtitle', 'e1'])
  expect(itemAudioKeys.one('e1')).toEqual(['item-audio', 'e1'])
})
