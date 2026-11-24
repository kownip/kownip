import { expect, test } from 'vitest'
import { MARK_LABEL, diffNotices, markOf, shortTitle, titleParts } from './roster'
import { makeMember, makeRoom } from './testing'

test.each(['ended', 'idle'] as const)('no gate mark in a room that is %s', (phase) => {
  const room = makeRoom({ phase, waiting_on: ['u1:d1'] })
  for (const gate of ['joining', 'catch_up'] as const) expect(markOf(makeMember({ gate }), room)).toBe('sync')
  expect(markOf(makeMember(), room)).toBe('sync')
})

test('gate marks show while the room runs', () => {
  const room = makeRoom({ phase: 'waiting', waiting_on: ['u1:d1'] })
  expect(markOf(makeMember({ gate: 'joining' }), room)).toBe('joining')
  expect(markOf(makeMember(), room)).toBe('waited')
})

test('a connected member who does not watch is idle, and no gate or stall mark applies to them', () => {
  const room = makeRoom({ phase: 'waiting', waiting_on: ['u1:d1'] })
  expect(markOf(makeMember({ watching: false }), room)).toBe('idle')
  expect(markOf(makeMember({ watching: false, gate: 'joining' }), room)).toBe('idle')
  expect(markOf(makeMember({ watching: false, stalled: true }), makeRoom({ phase: 'playing' }))).toBe('idle')
  expect(MARK_LABEL.idle).toBe('Idle')
})

test('a watching member keeps the gate marks', () => {
  const room = makeRoom({ phase: 'waiting', waiting_on: ['u1:d1'] })
  expect(markOf(makeMember({ watching: true }), room)).toBe('waited')
  expect(markOf(makeMember({ watching: true, gate: 'catch_up' }), room)).toBe('catch_up')
})

test('offline wins over idle, and cant_play stays', () => {
  const room = makeRoom()
  expect(markOf(makeMember({ watching: false, connected: false }), room)).toBe('offline')
  expect(markOf(makeMember({ watching: false, cant_play: 'no_codec' }), room)).toBe('cant_play')
})

test('titleParts reads the episode code that moss writes', () => {
  expect(titleParts('SPY x FAMILY S01E04 - The Prestigious School')).toEqual({ show: 'SPY x FAMILY', season: 1, episode: 4, episodeTitle: 'The Prestigious School' })
  expect(titleParts('Show S02E10')).toEqual({ show: 'Show', season: 2, episode: 10, episodeTitle: undefined })
  expect(titleParts('Dune')).toEqual({ show: 'Dune' })
  expect(shortTitle(titleParts('SPY x FAMILY S01E04 - X'))).toBe('SPY x FAMILY · S1 E4')
})

test('the host stopping the video is a line that names them', () => {
  const host = makeMember()
  const sam = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
  const prev = { members: [host, sam], room: makeRoom({ rev: 1 }) }
  const next = { members: [host, sam], room: makeRoom({ rev: 2, item_id: null, file_id: null, phase: 'idle', changed_by: 'u1:d1' }) }
  expect(diffNotices(prev, next, 'u2:d2')).toEqual(['Alex stopped the video'])
})
