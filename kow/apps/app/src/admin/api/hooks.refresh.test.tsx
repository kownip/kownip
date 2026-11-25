import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { useJobs } from './hooks'
import { reloadPrefs, setPrefs } from '../prefs'

const wrapper = ({ children }: { children: ReactNode }) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>
}

let calls: ReturnType<typeof vi.fn>

beforeEach(() => {
  localStorage.clear()
  reloadPrefs()
  calls = vi.fn(async () =>
    new Response(JSON.stringify({ items: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } }),
  )
  vi.stubGlobal('fetch', calls)
  vi.useFakeTimers()
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

/** Let the first fetch settle, then advance the timers by `ms`. */
async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms)
  })
}

test('polls at the chosen interval', async () => {
  renderHook(() => useJobs(), { wrapper })
  await advance(0)
  expect(calls).toHaveBeenCalledTimes(1)
  await advance(5000)
  expect(calls).toHaveBeenCalledTimes(2)
})

test('a longer interval waits for its own time', async () => {
  setPrefs({ refreshSeconds: 15 })
  renderHook(() => useJobs(), { wrapper })
  await advance(0)
  expect(calls).toHaveBeenCalledTimes(1)
  for (let second = 0; second < 10; second += 1) await advance(1000)
  expect(calls).toHaveBeenCalledTimes(1)
  for (let second = 0; second < 5; second += 1) await advance(1000)
  expect(calls).toHaveBeenCalledTimes(2)
})

test('Off stops polling', async () => {
  setPrefs({ refreshSeconds: 0 })
  renderHook(() => useJobs(), { wrapper })
  await advance(0)
  expect(calls).toHaveBeenCalledTimes(1)
  await advance(60000)
  expect(calls).toHaveBeenCalledTimes(1)
})
