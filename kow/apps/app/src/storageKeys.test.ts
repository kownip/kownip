import { afterEach, expect, test, vi } from 'vitest'
import { readStored } from '@kow/shared'
import { CARD_SIZE, readSize } from './cardSize'
import { LIBRARIES_PANE, PINS, SEARCH_VIEW } from './storageKeys'
import { readSwipes, DEFAULT_SWIPES } from './title/swipeActions'
import { cacheRow, dropCachedTitle, readCachedRow } from './home/deferredRows'
import type { Title } from './home/model'

afterEach(() => { localStorage.clear(); vi.restoreAllMocks() })

// What the code before the storage module wrote must read back the same.

test('card size: the plain string, and anything else reads as medium', () => {
  localStorage.setItem('kow-card-size', 'x-large')
  expect(readSize()).toBe('x-large')
  localStorage.setItem('kow-card-size', 'huge')
  expect(readStored(CARD_SIZE)).toBe('medium')
})

test('swipe actions: a saved object reads back, a bad slot keeps its default, a wrong shape gives the defaults', () => {
  const saved = { 'right-short': 'watched', 'right-long': 'none', 'left-short': 'play', 'left-long': 'restart' }
  localStorage.setItem('kow-swipe-actions', JSON.stringify(saved))
  expect(readSwipes()).toEqual(saved)
  localStorage.setItem('kow-swipe-actions', JSON.stringify({ ...saved, 'left-short': 7 }))
  expect(readSwipes()).toEqual({ ...saved, 'left-short': DEFAULT_SWIPES['left-short'] })
  for (const raw of ['[1,2]', '5', 'null', '"x"']) {
    localStorage.setItem('kow-swipe-actions', raw)
    expect(readSwipes()).toEqual(DEFAULT_SWIPES)
  }
})

test('pins, search view and libraries pane read back as saved, and a wrong shape gives the default', () => {
  localStorage.setItem('kow.pins', JSON.stringify(['a', 'b']))
  localStorage.setItem('kow.search.view', JSON.stringify('cards'))
  localStorage.setItem('kow.libraries.pane', '300')
  expect(readStored(PINS)).toEqual(['a', 'b'])
  expect(readStored(SEARCH_VIEW)).toBe('cards')
  expect(readStored(LIBRARIES_PANE)).toBe(300)
  localStorage.setItem('kow.pins', '{"a":1}')
  localStorage.setItem('kow.search.view', '"grid"')
  localStorage.setItem('kow.libraries.pane', '"wide"')
  expect(readStored(PINS)).toEqual([])
  expect(readStored(SEARCH_VIEW)).toBe('list')
  expect(readStored(LIBRARIES_PANE)).toBe(240)
})

test('Home row cache: a stored cache reads back, blocked storage never throws', () => {
  const key = 'kow.home.rows.v1:test'
  const titles = [{ id: 't1' }, { id: 't2' }] as unknown as Title[]
  localStorage.setItem(key, JSON.stringify({ row: { updated: Date.now(), items: titles } }))
  expect(readCachedRow(key, 'row')?.items).toEqual(titles)
  const restore = dropCachedTitle('t1')
  expect(readCachedRow(key, 'row')?.items).toEqual([titles[1]])
  restore()
  expect(readCachedRow(key, 'row')?.items).toEqual(titles)

  vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('blocked') })
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked') })
  expect(() => { cacheRow('kow.home.rows.v1:other', 'row', titles); dropCachedTitle('t1')() }).not.toThrow()
})
