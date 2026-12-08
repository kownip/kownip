import { expect, test } from 'vitest'
import { librariesQuery, libraryKeys } from './libraries'

/* Persisted rows and other screens depend on these key values: change one only on purpose. */
test('library keys', () => {
  expect(libraryKeys.all).toEqual(['libraries'])
  expect(librariesQuery().queryKey).toBe(libraryKeys.all)
})
