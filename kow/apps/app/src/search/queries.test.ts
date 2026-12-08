import { expect, test } from 'vitest'
import { searchKeys } from './queries'

test('search keys', () => {
  expect(searchKeys.all).toEqual(['search'])
  expect(searchKeys.quick('dune')).toEqual(['search', 'dune'])
  expect(searchKeys.page('dune', 'movie', 'l1')).toEqual(['search', 'page', 'dune', 'movie', 'l1'])
})
