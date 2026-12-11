import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { applyLook, getLook as readLook, installLook, setLook } from './look'
import { STORAGE_KEYS } from './storageKeys'

// The Reduce motion preference: how the choice and the device's setting give the answer.
const LOOK_KEY = STORAGE_KEYS.look

beforeEach(() => {
  localStorage.clear()
})

afterEach(() => { vi.unstubAllGlobals() })

test('reduce motion defaults to follow system and drops an unknown value', () => {
  expect(readLook().reduceMotion).toBe('system')
  localStorage.setItem(LOOK_KEY, '{"reduceMotion":"maybe"}')
  expect(readLook().reduceMotion).toBe('system')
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
