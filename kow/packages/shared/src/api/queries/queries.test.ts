import { skipToken } from '@tanstack/react-query'
import { expect, test } from 'vitest'
import { titleMetadataKeys, titleMetadataQuery } from './metadata'
import { serverInfoKeys, serverInfoQuery } from './serverInfo'
import { librariesQuery, libraryKeys } from './libraries'

/* Persisted rows and other screens depend on these key values: change one only on purpose. */
test('library keys', () => {
  expect(libraryKeys.all).toEqual(['libraries'])
  expect(librariesQuery().queryKey).toBe(libraryKeys.all)
})

test('title metadata keys', () => {
  expect(titleMetadataKeys.all).toEqual(['title-metadata'])
  expect(titleMetadataQuery('x').queryKey).toEqual(['title-metadata', 'x'])
  expect(titleMetadataQuery(undefined).queryKey).toEqual(['title-metadata', undefined])
  expect(titleMetadataQuery(undefined).queryFn).toBe(skipToken)
})

test('server info key', () => {
  expect(serverInfoKeys.all).toEqual(['server-info'])
  expect(serverInfoQuery().queryKey).toBe(serverInfoKeys.all)
  expect(serverInfoQuery().staleTime).toBe(300_000)
})
