import { afterEach, expect, test, vi } from 'vitest'
import { getConfig, loadConfig } from './config'

afterEach(() => vi.unstubAllGlobals())

test('config.json that never answers keeps the defaults', async () => {
  const fetchMock = vi.fn<typeof fetch>(async () => {
    throw new DOMException('signal timed out', 'TimeoutError')
  })
  vi.stubGlobal('fetch', fetchMock)
  await expect(loadConfig()).resolves.toEqual({ apiBase: '' })
  expect(fetchMock.mock.calls[0]?.[1]?.signal).toBeInstanceOf(AbortSignal)
  expect(getConfig()).toEqual({ apiBase: '' })
})
