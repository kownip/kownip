import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import { DEFAULT_LOOK, applyLook, getLook as readLook, installLook, setLook, useLook } from './look'
import { STORAGE_KEYS } from './storageKeys'

const LOOK_KEY = STORAGE_KEYS.look

beforeEach(() => {
  localStorage.clear()
})

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('defaults when nothing is stored', () => {
  expect(readLook()).toEqual(DEFAULT_LOOK)
  expect(readLook()).toEqual({ theme: 'glass', reduceTransparency: 'system', reduceMotion: 'system' })
})

test('ignores bad JSON and invalid values', () => {
  localStorage.setItem(LOOK_KEY, '{nope')
  expect(readLook()).toEqual(DEFAULT_LOOK)

  localStorage.setItem(LOOK_KEY, '{"theme":"neon","reduceTransparency":"on","reduceMotion":"maybe"}')
  expect(readLook()).toEqual({ theme: 'glass', reduceTransparency: 'on', reduceMotion: 'system' })
})

test('setLook writes one JSON object and useLook reacts', () => {
  const { result } = renderHook(() => useLook())
  act(() => result.current[1]({ reduceTransparency: 'off' }))
  expect(result.current[0].reduceTransparency).toBe('off')
  expect(JSON.parse(localStorage.getItem(LOOK_KEY)!)).toEqual({ theme: 'glass', reduceTransparency: 'off', reduceMotion: 'system' })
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

const isReduced = () => document.documentElement.hasAttribute('data-reduced-motion')

/** A device whose own setting is `reduced`. `change` is the person changing it there. */
function device(reduced: boolean) {
  const listeners: (() => void)[] = []
  const query = { matches: reduced, addEventListener: (_: string, listener: () => void) => { listeners.push(listener) } }
  vi.stubGlobal('matchMedia', (q: string) => (q.includes('reduced-motion: reduce') ? query : { matches: false, addEventListener() {} }))
  return { change: (to: boolean) => { query.matches = to; listeners.forEach((listener) => listener()) } }
}

test.each([
  { choice: 'system', deviceReduced: false, reduced: false },
  { choice: 'system', deviceReduced: true, reduced: true },
  { choice: 'on', deviceReduced: false, reduced: true },
  { choice: 'on', deviceReduced: true, reduced: true },
  { choice: 'off', deviceReduced: false, reduced: false },
  { choice: 'off', deviceReduced: true, reduced: false },
] as const)('reduce motion $choice on a device that says $deviceReduced: $reduced', ({ choice, deviceReduced, reduced }) => {
  device(deviceReduced)
  setLook({ reduceMotion: choice })
  expect(isReduced()).toBe(reduced)
})

test('follow system follows the device while the app runs; a choice holds against it', () => {
  const phone = device(false)
  installLook()
  expect(isReduced()).toBe(false)
  phone.change(true)
  expect(isReduced()).toBe(true)
  setLook({ reduceMotion: 'off' })
  phone.change(false)
  phone.change(true)
  expect(isReduced()).toBe(false)
})

test('another tab changes reduce motion here too', () => {
  device(false)
  installLook()
  localStorage.setItem(LOOK_KEY, '{"reduceMotion":"on"}')
  window.dispatchEvent(new StorageEvent('storage', { key: LOOK_KEY }))
  expect(isReduced()).toBe(true)
})

test('with no matchMedia, follow system is full motion', () => {
  vi.stubGlobal('matchMedia', undefined)
  applyLook()
  expect(isReduced()).toBe(false)
})
