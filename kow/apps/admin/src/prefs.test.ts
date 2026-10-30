import { afterEach, beforeEach, expect, test } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import {
  DEFAULT_PREFS,
  PREFS_KEY,
  applyPrefs,
  readPrefs,
  reloadPrefs,
  setPrefs,
  usePrefs,
  useRefreshInterval,
} from './prefs'

beforeEach(() => {
  localStorage.clear()
  reloadPrefs()
})

afterEach(cleanup)

test('defaults when nothing is stored', () => {
  expect(readPrefs()).toEqual(DEFAULT_PREFS)
  expect(readPrefs()).toEqual({ theme: 'glass', reduceTransparency: 'system', refreshSeconds: 5 })
})

test('ignores bad JSON and invalid values', () => {
  localStorage.setItem(PREFS_KEY, '{nope')
  expect(readPrefs()).toEqual(DEFAULT_PREFS)

  localStorage.setItem(PREFS_KEY, '{"theme":"neon","reduceTransparency":"on","refreshSeconds":7}')
  expect(readPrefs()).toEqual({ theme: 'glass', reduceTransparency: 'on', refreshSeconds: 5 })
})

test('setPrefs writes one JSON object and usePrefs reacts', () => {
  const { result } = renderHook(() => usePrefs())
  act(() => result.current[1]({ refreshSeconds: 60 }))
  expect(result.current[0].refreshSeconds).toBe(60)
  expect(JSON.parse(localStorage.getItem(PREFS_KEY)!)).toEqual({ theme: 'glass', reduceTransparency: 'system', refreshSeconds: 60 })
})

test('applyPrefs sets data-theme', () => {
  applyPrefs()
  expect(document.documentElement.getAttribute('data-theme')).toBe('glass')
})

test('reduce transparency sets and clears the attribute', () => {
  setPrefs({ reduceTransparency: 'on' })
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBe('on')
  setPrefs({ reduceTransparency: 'off' })
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBe('off')
  setPrefs({ reduceTransparency: 'system' })
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBeNull()
})

test('useRefreshInterval follows the preference', () => {
  const { result } = renderHook(() => useRefreshInterval())
  expect(result.current).toBe(5000)
  act(() => setPrefs({ refreshSeconds: 15 }))
  expect(result.current).toBe(15000)
  act(() => setPrefs({ refreshSeconds: 0 }))
  expect(result.current).toBe(false)
})
