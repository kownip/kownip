import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import { clearStored, defineKey, defineKeys, defineTextKey, readStored, storedKeys, subscribeStored, useStored, writeStored } from './storage'

afterEach(() => {
  cleanup()
  localStorage.clear()
  vi.restoreAllMocks()
})

const COUNT = defineKey<{ n: number }>('test.count', { n: 0 }, (raw) =>
  typeof raw === 'object' && raw !== null && typeof (raw as { n: unknown }).n === 'number' ? { n: (raw as { n: number }).n } : undefined)
const FLAG = defineTextKey('test.flag', false, (v) => v === 'on', (on) => (on ? 'on' : 'off'))

const block = () => {
  vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('blocked') })
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked') })
}

test('blocked storage: a read gives the initial value, a write never throws and lasts for the visit', () => {
  block()
  expect(readStored(COUNT)).toEqual({ n: 0 })
  expect(() => writeStored(COUNT, { n: 3 })).not.toThrow()
  expect(readStored(COUNT)).toEqual({ n: 3 })
  expect(storedKeys('test.')).toEqual([])
})

test('a damaged value reads as the initial value', () => {
  localStorage.setItem('test.count', '{nope')
  expect(readStored(COUNT)).toBe(COUNT.initial)
})

test('a value of the wrong shape reads as the initial value', () => {
  for (const raw of ['[1]', '"x"', 'null', '{"n":"7"}', '7']) {
    localStorage.setItem('test.count', raw)
    expect(readStored(COUNT)).toBe(COUNT.initial)
  }
})

test('the same object comes back until the stored string changes', () => {
  localStorage.setItem('test.count', '{"n":2}')
  const first = readStored(COUNT)
  expect(readStored(COUNT)).toBe(first)
  localStorage.setItem('test.count', '{"n":5}')
  expect(readStored(COUNT)).toEqual({ n: 5 })
})

test('a text key keeps its raw string, not JSON', () => {
  writeStored(FLAG, true)
  expect(localStorage.getItem('test.flag')).toBe('on')
  localStorage.setItem('test.flag', 'off')
  expect(readStored(FLAG)).toBe(false)
})

test('clearing removes the value', () => {
  writeStored(COUNT, { n: 4 })
  clearStored(COUNT)
  expect(localStorage.getItem('test.count')).toBeNull()
  expect(readStored(COUNT)).toBe(COUNT.initial)
})

test('a write is seen by a second reader in the same tab', () => {
  const a = renderHook(() => useStored(COUNT))
  const b = renderHook(() => useStored(COUNT))
  act(() => a.result.current[1]({ n: 9 }))
  expect(b.result.current[0]).toEqual({ n: 9 })
  act(() => b.result.current[1]((previous) => ({ n: previous.n + 1 })))
  expect(a.result.current[0]).toEqual({ n: 10 })
})

test('a change from another tab reaches the reader', () => {
  const { result } = renderHook(() => useStored(COUNT))
  localStorage.setItem('test.count', '{"n":6}')
  act(() => { window.dispatchEvent(new StorageEvent('storage', { key: 'test.count' })) })
  expect(result.current[0]).toEqual({ n: 6 })
  localStorage.clear()
  act(() => { window.dispatchEvent(new StorageEvent('storage', { key: null })) })
  expect(result.current[0]).toBe(COUNT.initial)
})

test('an event for another key does not notify', () => {
  const fn = vi.fn()
  const off = subscribeStored(COUNT, fn)
  window.dispatchEvent(new StorageEvent('storage', { key: 'other' }))
  expect(fn).not.toHaveBeenCalled()
  off()
  writeStored(COUNT, { n: 1 })
  expect(fn).not.toHaveBeenCalled()
})

test('a choice that blocked storage refused gives way to the other tab', () => {
  block()
  writeStored(COUNT, { n: 3 })
  vi.restoreAllMocks()
  localStorage.setItem('test.count', '{"n":8}')
  window.dispatchEvent(new StorageEvent('storage', { key: 'test.count' }))
  expect(readStored(COUNT)).toEqual({ n: 8 })
})

test('a family gives one key object for each id', () => {
  const byUser = defineKeys((id) => defineKey(`test.user.${id}`, 0, (raw) => (typeof raw === 'number' ? raw : undefined)))
  expect(byUser('a')).toBe(byUser('a'))
  writeStored(byUser('a'), 5)
  expect(readStored(byUser('a'))).toBe(5)
  expect(readStored(byUser('b'))).toBe(0)
  expect(storedKeys('test.user.')).toEqual(['test.user.a'])
})
