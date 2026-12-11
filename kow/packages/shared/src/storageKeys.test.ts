import { afterEach, expect, test } from 'vitest'
import { STORAGE_KEYS } from './storageKeys'
import { DEFAULT_LOOK, getLook } from './look'
import { readScheme } from './scheme'
import { RECENT_MAX, recentSearches } from './api/search'
import { SUBTITLE_STYLE, localSubtitleStyleStore } from './subtitles/store'
import { readStored } from './storage'

afterEach(() => localStorage.clear())

// What the code before the storage module wrote must read back the same.

test('look: a saved object, and a field that is wrong keeps its default', () => {
  localStorage.setItem(STORAGE_KEYS.look, JSON.stringify({ theme: 'glass', reduceTransparency: 'on', reduceMotion: 'off' }))
  expect(getLook()).toEqual({ theme: 'glass', reduceTransparency: 'on', reduceMotion: 'off' })
  localStorage.setItem(STORAGE_KEYS.look, JSON.stringify({ theme: 'neon', reduceTransparency: 'off' }))
  expect(getLook()).toEqual({ ...DEFAULT_LOOK, reduceTransparency: 'off' })
})

test('scheme: the plain id, and an old name, read as before', () => {
  localStorage.setItem(STORAGE_KEYS.scheme, 'ocean')
  expect(readScheme()).toBe('ocean')
  localStorage.setItem(STORAGE_KEYS.scheme, 'constructor')
  expect(readScheme()).toBe('moss')
})

test('recent searches: a saved list, and anything but strings is dropped', () => {
  localStorage.setItem(STORAGE_KEYS.recentSearches, JSON.stringify(['a', 3, 'b']))
  expect(recentSearches()).toEqual(['a', 'b'])
  localStorage.setItem(STORAGE_KEYS.recentSearches, JSON.stringify(Array.from({ length: 12 }, (_, i) => `q${i}`)))
  expect(recentSearches()).toHaveLength(RECENT_MAX)
  localStorage.setItem(STORAGE_KEYS.recentSearches, '{"a":1}')
  expect(recentSearches()).toEqual([])
})

test('subtitle style: the layers the old code saved read back the same', () => {
  const saved = { version: 1, preset: 'default', account: { size: 8 }, device: { color: '#ffff00' } }
  localStorage.setItem(STORAGE_KEYS.subtitleStyle, JSON.stringify(saved))
  expect(localSubtitleStyleStore.get()).toEqual(saved)
  expect(readStored(SUBTITLE_STYLE)).toEqual(saved)
})
