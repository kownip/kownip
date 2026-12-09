import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { downloadsChanged, followSearch } from '../../changed'
import { useRequests } from './queries/requests'
import { useClientItems } from './queries/downloadClients'
import { useDownloadQueue } from './queries/downloads'

let client: QueryClient
const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>

let answers: Record<string, unknown>
let fetched: string[]

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: 0 } } })
  answers = {}
  fetched = []
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const path = String(url).split('?')[0]!
    fetched.push(path)
    return new Response(JSON.stringify(answers[path] ?? { items: [] }), { status: 200, headers: { 'Content-Type': 'application/json' } })
  }))
  vi.useFakeTimers()
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

const advance = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms) })
const reads = (path: string) => fetched.filter((p) => p === path).length

/** Mounts the hook, lets its first read finish, then returns the reads that follow after `ms`. */
async function readsAfter(path: string, hook: () => unknown, ms: number) {
  renderHook(hook, { wrapper })
  await advance(0)
  const first = reads(path)
  await advance(ms)
  return reads(path) - first
}

const QUEUE = '/api/v1/admin/download-queue'
const REQUESTS = '/api/v1/requests'
const ITEMS = '/api/v1/admin/download-clients/c1/items'
const request = (over: object) => ({ id: 'r1', state: 'wanted', searching: false, ...over })

test('an empty download queue is read once a minute, not every 10 seconds', async () => {
  expect(await readsAfter(QUEUE, useDownloadQueue, 59_000)).toBe(0)
  await advance(1_000)
  expect(reads(QUEUE)).toBe(2)
})

test('a download queue with an entry is read every 10 seconds', async () => {
  answers[QUEUE] = { items: [{ id: 'g1', state: 'downloading' }] }
  expect(await readsAfter(QUEUE, useDownloadQueue, 30_000)).toBe(3)
})

test('requests are read once a minute until one is searching or downloading', async () => {
  answers[REQUESTS] = { items: [request({})], total: 1 }
  expect(await readsAfter(REQUESTS, () => useRequests(), 30_000)).toBe(0)
  cleanup()
  fetched = []
  answers[REQUESTS] = { items: [request({ searching: true })], total: 1 }
  expect(await readsAfter(REQUESTS, () => useRequests(), 30_000)).toBe(3)
  cleanup()
  fetched = []
  answers[REQUESTS] = { items: [request({ state: 'grabbed' })], total: 1 }
  expect(await readsAfter(REQUESTS, () => useRequests(), 30_000)).toBe(3)
})

test('a client with nothing downloading is read once a minute, one that downloads every 10 seconds', async () => {
  answers[ITEMS] = { items: [{ id: 'a', status: 'completed' }, { id: 'b', status: 'paused' }] }
  expect(await readsAfter(ITEMS, () => useClientItems('c1'), 30_000)).toBe(0)
  cleanup()
  fetched = []
  answers[ITEMS] = { items: [{ id: 'a', status: 'downloading' }] }
  expect(await readsAfter(ITEMS, () => useClientItems('c1'), 30_000)).toBe(3)
})

test('while a search job is followed the empty queue is read every 10 seconds', async () => {
  const stop = followSearch()
  expect(await readsAfter(QUEUE, useDownloadQueue, 30_000)).toBe(3)
  stop()
})

/* Last: a grab leaves the module's "expecting downloads" window open for five minutes of the fake clock. */
test('a grab made here reads the queue at once and keeps the 10 second rate while the queue is still empty', async () => {
  renderHook(() => useDownloadQueue(), { wrapper })
  await advance(0)
  expect(reads(QUEUE)).toBe(1)
  await act(async () => { downloadsChanged(client) })
  await advance(0)
  expect(reads(QUEUE)).toBe(2)
  await advance(10_000)
  expect(reads(QUEUE)).toBe(3)
  await advance(5 * 60_000 + 10_000)
  const busy = reads(QUEUE)
  await advance(120_000)
  expect(reads(QUEUE) - busy).toBe(2)
})
