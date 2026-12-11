import { type ReactNode } from 'react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { searchTiming, useTitleSearch } from './searches'
import { acquisitionClient } from '../testAcquisition'

const toast = vi.fn()
const showError = vi.fn()
vi.mock('@kow/shared', async (original) => ({ ...(await original<typeof import('@kow/shared')>()), useToast: () => toast, useErrorToast: () => showError }))

const job = (state: string, extra: object = {}) => ({ id: 'j1', kind: 'title-search', key: 'movie:m1', state, ...extra })
const done = { wanted: 1, searched: 1, grabbed: 1, nothing_found: 0, failed: 0, searches: [{ kind: 'movie', id: 'm1', outcome: 'grabbed', release_title: 'Dune.2021' }] }
const OUTCOME = 'Search done: grabbed Dune.2021'

type Answer = [status: number, body: unknown]
let reads: Answer[]
let readCount: number
let client: QueryClient
const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>

beforeEach(() => {
  searchTiming.pollMs = 1
  readCount = 0
  toast.mockClear()
  showError.mockClear()
  client = acquisitionClient({ defaultOptions: { queries: { retry: 1, retryDelay: 1 } } })
  vi.stubGlobal('fetch', vi.fn(async (_url: string, init?: RequestInit) => {
    const [status, body] = init?.method === 'POST' ? [202, { ...job('queued'), promoted: false }] : reads[Math.min(readCount++, reads.length - 1)]!
    return new Response(JSON.stringify(body), { status })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const outcomes = () => toast.mock.calls.filter(([text]) => text === OUTCOME)

test('a read that keeps failing shows one error and stops reading', async () => {
  reads = [[200, job('running')], [503, { error: { code: 'unavailable', message: 'busy' } }]]
  const { result } = renderHook(() => useTitleSearch(), { wrapper })
  await act(() => result.current('movie', 'm1'))
  await waitFor(() => expect(showError).toHaveBeenCalledTimes(1))
  expect(showError.mock.calls[0]?.[1]).toBe("Couldn't read the search's progress")
  const seen = readCount
  await new Promise((r) => setTimeout(r, 50))
  expect(readCount).toBe(seen)
  expect(showError).toHaveBeenCalledTimes(1)
  expect(outcomes()).toHaveLength(0)
})

test('a search started again after its reads failed follows the same job to its outcome', async () => {
  reads = [[200, job('running')], [503, { error: { code: 'unavailable', message: 'busy' } }]]
  const { result } = renderHook(() => useTitleSearch(), { wrapper })
  await act(() => result.current('movie', 'm1'))
  await waitFor(() => expect(showError).toHaveBeenCalledTimes(1))
  readCount = 0
  reads = [[200, job('running')], [200, job('completed', { result: done })]]
  await act(() => result.current('movie', 'm1'))
  await waitFor(() => expect(outcomes()).toHaveLength(1))
  expect(showError).toHaveBeenCalledTimes(1)
})
