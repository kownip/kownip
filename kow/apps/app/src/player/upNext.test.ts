import { describe, expect, it } from 'vitest'
import { episodeLine, pickNext } from './upNext'
import type { components } from '@kow/shared'

type Item = components['schemas']['SeriesEpisodeItem']
const ep = (season: number, number: number, more: Partial<Item> = {}): Item =>
  ({ id: `s${season}e${number}`, series_id: 'x', season_number: season, number, title: '', availability: 'available', playable: true, files: [], ...more })

describe('pickNext', () => {
  const list = [ep(1, 1), ep(1, 2), ep(1, 3, { id: undefined, playable: false, availability: 'missing' }), ep(1, 4), ep(2, 1), ep(0, 1), ep(0, 2)]

  it('takes the next playable episode of the season, past one without a file', () => {
    expect(pickNext(list, { season: 1, number: 1 })?.id).toBe('s1e2')
    expect(pickNext(list, { season: 1, number: 2 })?.id).toBe('s1e4')
  })

  it('goes on to the next season; the last episode has none', () => {
    expect(pickNext(list, { season: 1, number: 4 })?.id).toBe('s2e1')
    expect(pickNext(list, { season: 2, number: 1 })).toBeUndefined()
  })

  it('a special goes to the next special, then to season 1 (as moss)', () => {
    expect(pickNext(list, { season: 0, number: 1 })?.id).toBe('s0e2')
    expect(pickNext(list, { season: 0, number: 2 })?.id).toBe('s1e1')
  })
})

it('episodeLine', () => {
  expect(episodeLine('Show', 2, 5)).toBe('Show · S2 E5')
  expect(episodeLine('Show', 0, 3)).toBe('Show · Special 3')
})
