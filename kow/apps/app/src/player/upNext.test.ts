import { describe, expect, it } from 'vitest'
import { episodeLabel, episodeLine, nextUpOf, notInLibrary } from './upNext'

const ep = (season_number: number, number: number) => ({ id: `s${season_number}e${number}`, season_number, number, title: `T${number}` })
const next = { ...ep(1, 6), series_id: 's', season_id: 'z' }

it('episodeLine and episodeLabel', () => {
  expect(episodeLine('Show', ep(2, 5))).toBe('Show · S2 E5')
  expect(episodeLine('Show', ep(0, 3))).toBe('Show · Special 3')
  expect(episodeLabel(ep(1, 4))).toBe('S1 E4')
})

describe('notInLibrary', () => {
  it('names one or two episodes and counts more', () => {
    expect(notInLibrary([ep(1, 4)])).toBe('S1 E4 is not in your library')
    expect(notInLibrary([ep(1, 4), ep(1, 5)])).toBe('S1 E4 and S1 E5 are not in your library')
    expect(notInLibrary([ep(1, 4), ep(1, 5), ep(2, 1)])).toBe('3 episodes are not in your library')
  })
})

describe('nextUpOf', () => {
  it('has no note when the next episode follows directly', () => {
    expect(nextUpOf({ ...next, skipped: [] }, 'Show')).toEqual({ id: 's1e6', title: 'T6', sub: 'Show · S1 E6' })
    expect(nextUpOf(next, 'Show')).not.toHaveProperty('note')
  })

  it('says which episodes were passed over', () => {
    expect(nextUpOf({ ...next, skipped: [ep(1, 4)] }, 'Show').note).toBe('S1 E4 is not in your library. Up next: S1 E6.')
    expect(nextUpOf({ ...next, skipped: [ep(1, 4), ep(1, 5)] }, 'Show').note).toBe('S1 E4 and S1 E5 are not in your library. Up next: S1 E6.')
  })

  it('names an untitled episode by its number, and leaves the line empty until the series is known', () => {
    expect(nextUpOf({ ...next, title: '' }, undefined)).toMatchObject({ title: 'Episode 6', sub: '' })
  })
})
