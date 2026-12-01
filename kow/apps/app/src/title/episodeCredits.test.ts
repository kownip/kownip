import { expect, test } from 'vitest'
import { episodeCredits } from './episodeCredits'

const credit = (id: string, extra: object) => ({ provider: 'tmdb', provider_id: id, credit_id: id, name: `Name ${id}`, original_name: '', gender: 0, known_for_department: '', popularity: 0, profile_url: '', character: '', department: '', job: '', order: null, episode_count: 0, ...extra })

test('guest stars are the cast numbered from 500; the rest are regulars, in credit order', () => {
  const c = episodeCredits([credit('g', { character: 'Guest', order: 501 }), credit('b', { character: 'B', order: 1 }), credit('a', { character: 'A', order: 0 })], [])
  expect(c.cast.map((p) => p.role)).toEqual(['A', 'B'])
  expect(c.guests.map((p) => p.role)).toEqual(['Guest'])
})

test('a person with two characters is listed once, with both', () => {
  const c = episodeCredits([credit('a', { character: 'Nurse', order: 0 }), credit('a', { character: 'Teacher', order: 0 })], [])
  expect(c.cast).toEqual([{ id: 'a', name: 'Name a', role: 'Nurse, Teacher', photo: '' }])
})

test("each person carries moss's photo path", () => {
  const c = episodeCredits([credit('a', { order: 0, profile_url: '/images/people/p1/profile' }), credit('b', { order: 1 })], [])
  expect(c.cast.map((p) => p.photo)).toEqual(['/images/people/p1/profile', ''])
})

test('directors and writers by name; crew grouped by department, Directing first', () => {
  const c = episodeCredits([], [
    credit('e', { department: 'Editing', job: 'Editor' }),
    credit('w', { department: 'Writing', job: 'Teleplay' }),
    credit('w', { department: 'Writing', job: 'Story' }),
    credit('s', { department: 'Writing', job: 'Story Editor' }),
    credit('d', { department: 'Directing', job: 'Director' }),
    credit('x', { department: 'Zebra', job: 'Wrangler' }),
  ])
  expect(c.directors).toEqual(['Name d'])
  expect(c.writers).toEqual(['Name w'])
  expect(c.crew.map((g) => g.department)).toEqual(['Directing', 'Writing', 'Editing', 'Zebra'])
  expect(c.crew[1]!.people).toEqual([{ id: 'w', name: 'Name w', role: 'Teleplay, Story', photo: '' }, { id: 's', name: 'Name s', role: 'Story Editor', photo: '' }])
})
