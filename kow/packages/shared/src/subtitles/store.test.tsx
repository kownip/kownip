import { afterEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { hasCustomLook, localSubtitleStyleStore, normalizeLayers, resolveLayers, useSubtitleStyle, type SubtitleStyleStore } from './store'
import { STORAGE_KEYS } from '../storageKeys'
import { DEFAULT_SUBTITLE_STYLE as D } from './style'

afterEach(() => { cleanup(); localStorage.clear(); vi.restoreAllMocks() })

test('resolveLayers = preset, account, device', () => {
  const s = resolveLayers({ version: 1, preset: 'default', account: { size: 7 }, device: { size: 9 } })
  expect(s.size).toBe(9)
  expect(resolveLayers({ version: 1, preset: 'gone', account: { size: 7 }, device: null }).size).toBe(7)
})

test('normalizeLayers tolerates garbage', () => {
  expect(normalizeLayers('x').account).toEqual({})
  expect(normalizeLayers({ account: { size: 'big' }, device: 3 }).device).toEqual({})
})

test('local store survives broken JSON and blocked storage', () => {
  localStorage.setItem(STORAGE_KEYS.subtitleStyle, '{nope')
  expect(localSubtitleStyleStore.get()).toMatchObject({ account: {}, device: null })
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked') })
  expect(() => localSubtitleStyleStore.put({ version: 1, preset: 'default', account: {}, device: null })).not.toThrow()
})

test('hook saves changes and reads them back', async () => {
  const { result } = renderHook(() => useSubtitleStyle())
  expect(result.current.style).toEqual(D)
  act(() => result.current.setAccount({ size: 8 }))
  act(() => result.current.setDevice({ color: '#ffff00' }))
  expect(result.current.style).toMatchObject({ size: 8, color: '#ffff00' })
  await waitFor(() => expect(JSON.parse(localStorage.getItem(STORAGE_KEYS.subtitleStyle)!).device).toEqual({ color: '#ffff00' }))
  act(() => result.current.setDevice(null))
  expect(result.current.style.color).toBe(D.color)
  const again = renderHook(() => useSubtitleStyle())
  expect(again.result.current.style.size).toBe(8)
})

test('a new preset or a reset keeps the file-styling choice but drops the look', () => {
  const { result } = renderHook(() => useSubtitleStyle())
  act(() => result.current.setAccount({ size: 8, overrideEmbedded: false }))
  expect(hasCustomLook(result.current.layers.account)).toBe(true)
  act(() => result.current.setPreset('default'))
  expect(result.current.layers.account).toEqual({ overrideEmbedded: false })
  expect(hasCustomLook(result.current.layers.account)).toBe(false)
  act(() => result.current.setAccount({ size: 9 }))
  act(() => result.current.reset())
  expect(result.current.layers.account).toEqual({ overrideEmbedded: false })
  expect(result.current.style.overrideEmbedded).toBe(false)
})

test('hook works with an async store', async () => {
  const store: SubtitleStyleStore = {
    get: async () => ({ version: 1, preset: 'default', account: { size: 10 }, device: null }),
    put: async () => { throw new Error('offline') },
  }
  const { result } = renderHook(() => useSubtitleStyle(store))
  expect(result.current.ready).toBe(false)
  await waitFor(() => expect(result.current.ready).toBe(true))
  expect(result.current.style.size).toBe(10)
  act(() => result.current.setAccount({ size: 4 }))
  expect(result.current.style.size).toBe(4)
})

test('the style changes when the stored layers change elsewhere (another tab, or the preference that follows the user)', () => {
  const { result } = renderHook(() => useSubtitleStyle())
  expect(result.current.style.size).toBe(D.size)
  act(() => localSubtitleStyleStore.put({ version: 1, preset: 'default', account: { size: 7 }, device: { color: '#ff0000' } }))
  expect(result.current.style.size).toBe(7)
  expect(result.current.layers.device).toEqual({ color: '#ff0000' })
})
