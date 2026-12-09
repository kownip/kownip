import { afterEach, beforeEach, expect, test } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import {
  DEFAULT_PREFS,
  getPrefs as readPrefs,
  setPrefs,
  usePrefs,
  useRefreshInterval,
} from './prefs'
import { ADMIN_KEYS } from './storageKeys'

const PREFS_KEY = ADMIN_KEYS.prefs

beforeEach(() => {
  localStorage.clear()
})

afterEach(cleanup)

test('defaults when nothing is stored', () => {
  expect(readPrefs()).toEqual(DEFAULT_PREFS)
  expect(readPrefs()).toEqual({ refreshSeconds: 5 })
})

test('ignores bad JSON and invalid values', () => {
  localStorage.setItem(PREFS_KEY, '{nope')
  expect(readPrefs()).toEqual(DEFAULT_PREFS)

  localStorage.setItem(PREFS_KEY, '{"refreshSeconds":7}')
  expect(readPrefs()).toEqual({ refreshSeconds: 5 })
})

test('setPrefs writes one JSON object and usePrefs reacts', () => {
  const { result } = renderHook(() => usePrefs())
  act(() => result.current[1]({ refreshSeconds: 60 }))
  expect(result.current[0].refreshSeconds).toBe(60)
  expect(JSON.parse(localStorage.getItem(PREFS_KEY)!)).toEqual({ refreshSeconds: 60 })
})

test('useRefreshInterval follows the preference', () => {
  const { result } = renderHook(() => useRefreshInterval())
  expect(result.current).toBe(5000)
  act(() => setPrefs({ refreshSeconds: 15 }))
  expect(result.current).toBe(15000)
  act(() => setPrefs({ refreshSeconds: 0 }))
  expect(result.current).toBe(false)
})
