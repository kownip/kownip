import { expect, test } from 'vitest'
import { usesOf } from './DeleteProfileDialog'
import { inUseText } from './clientWrites'

test('a profile in use lists each use, and an unused one none', () => {
  expect(usesOf({ server_default: true, libraries: 1, movies: 2, series: 0, requests: 1 }))
    .toEqual(['the server default', '1 library default', '2 movies', '1 request'])
  expect(usesOf({ server_default: false, libraries: 0, movies: 0, series: 0, requests: 0 })).toEqual([])
})

test('a pinned client names its indexers and counts its requests', () => {
  expect(inUseText({ indexers: [{ id: 'i1', name: 'Geek' }], requests: [] }))
    .toBe('the indexer Geek sends its downloads to this client. Set them to another client first.')
  expect(inUseText({ indexers: [{ id: 'i1', name: 'A' }, { id: 'i2', name: 'B' }], requests: ['r1', 'r2'] }))
    .toBe('the indexers A, B and 2 open requests send their downloads to this client. Set them to another client first.')
})
