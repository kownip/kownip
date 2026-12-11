import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { QueryClient, QueryObserver, type QueryKey } from '@tanstack/react-query'
import { coveredBy, StreamRefresher, THROTTLE_MS } from './refresh'

let client: QueryClient
let refresher: StreamRefresher
let reads: Map<string, number>
let stops: (() => void)[]
/** Answers that wait until `release` is called. */
let held: (() => void)[] | null

const name = (key: QueryKey) => JSON.stringify(key)
const readsOf = (key: QueryKey) => reads.get(name(key)) ?? 0

/** An active query (a page shows it) that counts its reads. */
async function watch(key: QueryKey) {
  const observer = new QueryObserver(client, {
    queryKey: key,
    queryFn: async () => {
      reads.set(name(key), readsOf(key) + 1)
      if (held) await new Promise<void>((resolve) => held!.push(resolve))
      return readsOf(key)
    },
  })
  stops.push(observer.subscribe(() => {}))
  await vi.advanceTimersByTimeAsync(0)
}

const tick = (ms = 0) => vi.advanceTimersByTimeAsync(ms)

beforeEach(() => {
  vi.useFakeTimers()
  client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } })
  reads = new Map()
  stops = []
  held = null
  refresher = new StreamRefresher(client, ['job', 'grab', 'request'])
})

afterEach(() => {
  refresher.stop()
  stops.forEach((stop) => stop())
  client.clear()
  vi.useRealTimers()
})

test('the keys the stream covers, and those it does not', () => {
  expect(coveredBy(['jobs'])).toEqual({ kind: 'job' })
  expect(coveredBy(['job', 'j1'])).toEqual({ kind: 'job', id: 'j1' })
  expect(coveredBy(['job-tasks', 'j1', 'failed'])).toEqual({ kind: 'job', id: 'j1' })
  expect(coveredBy(['task', 't1'])).toEqual({ kind: 'job' })
  expect(coveredBy(['grabs', 'one', 'g1'])).toEqual({ kind: 'grab', id: 'g1' })
  expect(coveredBy(['grabs', 'request', 'r1'])).toEqual({ kind: 'grab' })
  expect(coveredBy(['download-queue'])).toEqual({ kind: 'grab' })
  expect(coveredBy(['download-history'])).toEqual({ kind: 'grab' })
  expect(coveredBy(['title-requests', 'one', 'r1'])).toEqual({ kind: 'request', id: 'r1' })
  expect(coveredBy(['title-requests', 'pending', 12])).toEqual({ kind: 'request' })
  expect(coveredBy(['my-requests'])).toEqual({ kind: 'request' })
  // A query that does not run (no id) is not a row.
  expect(coveredBy(['job', undefined])).toBeNull()
  // Polled on: samples, a log with its own stream, the scheduler, and the title page's panel.
  for (const key of [['dashboard'], ['job-logs', 'j1', true], ['queue'], ['schedules'], ['title-acquisition', 'm1'], ['client-items', 'c1']]) {
    expect(coveredBy(key)).toBeNull()
  }
})

test('a connected reset reads again only what was read before the socket was asked for', async () => {
  await watch(['jobs'])
  refresher.connecting()
  await watch(['job', 'j1'])
  refresher.reset('connected')
  await tick()
  expect(readsOf(['jobs'])).toBe(2)
  expect(readsOf(['job', 'j1'])).toBe(1)
})

test('an overflow reset reads everything again', async () => {
  refresher.connecting()
  await watch(['jobs'])
  await watch(['my-requests'])
  await watch(['dashboard'])
  refresher.reset('overflow')
  await tick()
  expect(readsOf(['jobs'])).toBe(2)
  expect(readsOf(['my-requests'])).toBe(2)
  expect(readsOf(['dashboard'])).toBe(1)
})

test('a change reads the lists of its kind and its rows, not other rows or kinds', async () => {
  for (const key of [['jobs'], ['job', 'j1'], ['job', 'j2'], ['job-tasks', 'j1', 'failed'], ['grabs', 'one', 'g1'], ['download-queue']]) await watch(key)
  refresher.change('job', ['j1'])
  await tick()
  expect(readsOf(['jobs'])).toBe(2)
  expect(readsOf(['job', 'j1'])).toBe(2)
  expect(readsOf(['job-tasks', 'j1', 'failed'])).toBe(2)
  expect(readsOf(['job', 'j2'])).toBe(1)
  expect(readsOf(['grabs', 'one', 'g1'])).toBe(1)
  expect(readsOf(['download-queue'])).toBe(1)
})

test('changes are read at most once per throttle step', async () => {
  await watch(['jobs'])
  refresher.change('job', ['j1'])
  await tick()
  expect(readsOf(['jobs'])).toBe(2)
  refresher.change('job', ['j1'])
  refresher.change('job', ['j2'])
  await tick(THROTTLE_MS - 1)
  expect(readsOf(['jobs'])).toBe(2)
  await tick(1)
  expect(readsOf(['jobs'])).toBe(3)
  await tick(10 * THROTTLE_MS)
  expect(readsOf(['jobs'])).toBe(3)
})

test('a query that is fetching is not canceled; it is read again once that fetch ended', async () => {
  held = []
  await watch(['jobs'])
  // The first read is still out when a change comes: it may have been answered before the change.
  refresher.change('job', ['j1'])
  await tick(3 * THROTTLE_MS)
  expect(readsOf(['jobs'])).toBe(1)
  const release = held
  held = null
  release.forEach((done) => done())
  await tick(THROTTLE_MS)
  expect(readsOf(['jobs'])).toBe(2)
  await tick(10 * THROTTLE_MS)
  expect(readsOf(['jobs'])).toBe(2)
})

test('an answer read after the change came is not read again', async () => {
  await watch(['jobs'])
  refresher.change('job', ['j1'])
  await tick()
  refresher.change('job', ['j1'])
  void client.refetchQueries({ queryKey: ['jobs'] })
  await tick(THROTTLE_MS)
  expect(readsOf(['jobs'])).toBe(3)
})

test('a query no page shows is marked old, not read', async () => {
  await watch(['jobs'])
  stops.pop()!()
  refresher.change('job', ['j1'])
  await tick()
  expect(readsOf(['jobs'])).toBe(1)
  expect(client.getQueryState(['jobs'])?.isInvalidated).toBe(true)
})

test('a user who is not an administrator: only request queries follow the stream', async () => {
  refresher.stop()
  refresher = new StreamRefresher(client, ['request'])
  await watch(['jobs'])
  await watch(['download-queue'])
  await watch(['my-requests'])
  refresher.connecting()
  refresher.reset('connected')
  refresher.change('job', ['j1'])
  await tick(THROTTLE_MS)
  expect(readsOf(['jobs'])).toBe(1)
  expect(readsOf(['download-queue'])).toBe(1)
  expect(readsOf(['my-requests'])).toBe(2)
  expect(client.getQueryState(['jobs'])?.isInvalidated).toBe(false)
})
