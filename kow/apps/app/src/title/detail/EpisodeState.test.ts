import { expect, test } from 'vitest'
import type { EpisodeActivity } from '../acquisition'
import { episodeState } from './EpisodeState'
import type { EpisodeListItem } from './model'

const ep = (over: Partial<EpisodeListItem>) => ({ series_id: 's1', season_number: 1, number: 1, title: 'Pilot', availability: 'missing', playable: false, files: [], ...over }) as EpisodeListItem
const owned = ep({ id: 'e1', availability: 'available', playable: true })
const wanted = { unmonitored: false }
const left = { unmonitored: true, off: 'episode' as const }
const activity = (kind: EpisodeActivity['kind'], progress?: number) => ({ kind, item: {}, grab: null, request: null, progress }) as unknown as EpisodeActivity

test('an episode here shows its quality, or the resolution when moss has no name', () => {
  expect(episodeState(owned, null, false, wanted, 'WEBDL-1080p')).toMatchObject({ kind: 'file', text: 'WEBDL-1080p' })
  expect(episodeState(owned, null, false, left, '1080p')).toMatchObject({ kind: 'file', text: '1080p' })
})

test('an aired episode that is not here is missing only while search wants it', () => {
  expect(episodeState(ep({}), null, false, wanted, undefined).kind).toBe('missing')
  expect(episodeState(ep({}), null, false, undefined, undefined).kind).toBe('missing')
  expect(episodeState(ep({}), null, false, left, undefined).kind).toBe('none')
})

test('not aired comes before monitoring', () => {
  expect(episodeState(ep({ availability: 'unaired', air_date: '2030-03-03' }), null, false, left, undefined)).toMatchObject({ kind: 'unaired', tip: 'Airs Mar 3, 2030' })
})

test('a download or a search that runs comes first, with its progress and tone', () => {
  expect(episodeState(owned, activity('downloading', 0.42), false, wanted, '1080p')).toMatchObject({ kind: 'activity', activity: 'downloading', tone: 'running', progress: 0.42 })
  expect(episodeState(ep({}), activity('failed'), false, left, undefined)).toMatchObject({ kind: 'activity', tone: 'negative' })
  expect(episodeState(ep({}), null, true, left, undefined)).toMatchObject({ kind: 'activity', activity: 'search', tip: 'Searching' })
})
