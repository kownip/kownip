import { afterEach, beforeEach, expect, test } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import { DEFAULT_LOOK, applyLook, getLook as readLook, setLook, useLook } from './look'
import { STORAGE_KEYS } from './storageKeys'

const LOOK_KEY = STORAGE_KEYS.look

beforeEach(() => {
  localStorage.clear()
})

afterEach(cleanup)

test('defaults when nothing is stored', () => {
  expect(readLook()).toEqual(DEFAULT_LOOK)
  expect(readLook()).toEqual({ theme: 'glass', reduceTransparency: 'system' })
})

test('ignores bad JSON and invalid values', () => {
  localStorage.setItem(LOOK_KEY, '{nope')
  expect(readLook()).toEqual(DEFAULT_LOOK)

  localStorage.setItem(LOOK_KEY, '{"theme":"neon","reduceTransparency":"on"}')
  expect(readLook()).toEqual({ theme: 'glass', reduceTransparency: 'on' })
})

test('setLook writes one JSON object and useLook reacts', () => {
  const { result } = renderHook(() => useLook())
  act(() => result.current[1]({ reduceTransparency: 'off' }))
  expect(result.current[0].reduceTransparency).toBe('off')
  expect(JSON.parse(localStorage.getItem(LOOK_KEY)!)).toEqual({ theme: 'glass', reduceTransparency: 'off' })
})

test('applyLook sets data-theme', () => {
  applyLook()
  expect(document.documentElement.getAttribute('data-theme')).toBe('glass')
})

test('reduce transparency sets and clears the attribute', () => {
  setLook({ reduceTransparency: 'on' })
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBe('on')
  setLook({ reduceTransparency: 'off' })
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBe('off')
  setLook({ reduceTransparency: 'system' })
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBeNull()
})
