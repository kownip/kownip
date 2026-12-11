import { expect, test } from 'vitest'
import { chooseFeatured } from './heroChoice'
import type { Title } from './model'

const t = (id: string, poster?: string) => ({ id, poster }) as Title

test('the first title with a poster, else the first', () => {
  expect(chooseFeatured([])).toBeUndefined()
  expect(chooseFeatured([t('a'), t('b')])?.id).toBe('a')
  expect(chooseFeatured([t('a'), t('b', '/b'), t('c', '/c')])?.id).toBe('b')
})

test('a title with a poster is kept while it stays in the row', () => {
  expect(chooseFeatured([t('new', '/new'), t('a', '/a'), t('b', '/b')], 'b')?.id).toBe('b')
  expect(chooseFeatured([t('a', '/a')], 'b')?.id).toBe('a')
})

test('a title without a poster is kept until another has one, unless its own arrives', () => {
  expect(chooseFeatured([t('new'), t('a')], 'a')?.id).toBe('a')
  expect(chooseFeatured([t('new'), t('a'), t('b', '/b')], 'a')?.id).toBe('b')
  expect(chooseFeatured([t('a'), t('b', '/b')], 'b')?.id).toBe('b')
  expect(chooseFeatured([t('new', '/new'), t('a', '/a')], 'a')?.id).toBe('a')
})
