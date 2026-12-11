import { expect, test } from 'vitest'
import { libraryKeys } from '@kow/shared'
import { searchKeys } from '../queries/search'
import { continueKeys, episodeKeys, oneLibraryKeys, progressKeys, seriesProgressKeys, titleKeys } from '../queries/titles'
import { coveredBy } from './refresh'

test('library change frames cover libraries, search, home rows, titles and progress', () => {
  expect(coveredBy(libraryKeys.all)).toEqual({ kind: 'library' })
  expect(coveredBy(searchKeys.all)).toEqual({ kind: 'library' })
  expect(coveredBy(searchKeys.quick('heat'))).toEqual({ kind: 'library' })
  expect(coveredBy(searchKeys.page('heat', 'movie', 'lib-1'))).toEqual({ kind: 'library' })
  expect(coveredBy(['search-online', 'heat', 'movie', undefined])).toEqual({ kind: 'library' })
  expect(coveredBy(oneLibraryKeys.one('lib-1'))).toEqual({ kind: 'library', id: 'lib-1' })
  expect(coveredBy(titleKeys.one('m1'))).toEqual({ kind: 'library' })
  expect(coveredBy(episodeKeys.one('e1'))).toEqual({ kind: 'library' })
  expect(coveredBy(progressKeys.item('m1'))).toEqual({ kind: 'library' })
  expect(coveredBy(seriesProgressKeys.series('s1'))).toEqual({ kind: 'library' })
  expect(coveredBy(continueKeys.all)).toEqual({ kind: 'library' })
  expect(coveredBy(['title-acquisition', 'm1'])).toEqual({ kind: 'library' })
})
