import { StrictMode, type ReactNode } from 'react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { jobKeys } from '@kow/shared'
import { searchTiming, useTitleSearch } from './searches'
import { acquisitionClient } from '../testAcquisition'

const toast = vi.fn()
const showError = vi.fn()
vi.mock('@kow/shared', async (original) => ({ ...(await original<typeof import('@kow/shared')>()), useToast: () => toast, useErrorToast: () => showError }))

const job = (state: string, extra: object = {}) => ({ id: 'j1', kind: 'title-search', key: 'movie:m1', state, ...extra })
const done = { wanted: 1, searched: 1, grabbed: 1, nothing_found: 0, failed: 0, searches: [{ kind: 'movie', id: 'm1', outcome: 'grabbed', release_title: 'Dune.2021' }] }
const OUTCOME = 'Search done: grabbed Dune.2021'
const CONTINUES = 'The search continues. Its job is in the admin portal under Jobs.'

type Answer = [status: number, body: unknown]
let reads: Answer[]
let readCount: number
let client: QueryClient
const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>
const strict = ({ children }: { children: ReactNode }) => <StrictMode>{wrapper({ children })}</StrictMode>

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

test('a read that fails once and then works still shows the outcome', async () => {
  reads = [[200, job('running')], [503, { error: { code: 'unavailable', message: 'busy' } }], [200, job('completed', { result: done })]]
  const { result } = renderHook(() => useTitleSearch(), { wrapper })
  await act(() => result.current('movie', 'm1'))
  await waitFor(() => expect(outcomes()).toHaveLength(1))
  expect(showError).not.toHaveBeenCalled()
})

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

test('the outcome shows once, in StrictMode and when the job is read again after it ended', async () => {
  reads = [[200, job('running')], [200, job('completed', { result: done })]]
  const { result } = renderHook(() => useTitleSearch(), { wrapper: strict })
  await act(() => result.current('movie', 'm1'))
  await waitFor(() => expect(outcomes()).toHaveLength(1))
  await act(() => client.refetchQueries({ queryKey: jobKeys.all }))
  await new Promise((r) => setTimeout(r, 20))
  expect(outcomes()).toHaveLength(1)
  expect(toast).not.toHaveBeenCalledWith(CONTINUES)
})

test('the same job started twice is followed and announced once', async () => {
  reads = [[200, job('running')], [200, job('completed', { result: done })]]
  const { result } = renderHook(() => useTitleSearch(), { wrapper })
  await act(async () => { await result.current('movie', 'm1'); await result.current('movie', 'm1') })
  await waitFor(() => expect(outcomes()).toHaveLength(1))
  await new Promise((r) => setTimeout(r, 20))
  expect(outcomes()).toHaveLength(1)
})

test('leaving the page while the job runs says that it continues, once', async () => {
  reads = [[200, job('running')]]
  const { result, unmount } = renderHook(() => useTitleSearch(), { wrapper })
  await act(() => result.current('movie', 'm1'))
  await waitFor(() => expect(readCount).toBeGreaterThan(0))
  unmount()
  await waitFor(() => expect(toast).toHaveBeenCalledWith(CONTINUES))
  expect(toast.mock.calls.filter(([text]) => text === CONTINUES)).toHaveLength(1)
  const seen = readCount
  await new Promise((r) => setTimeout(r, 30))
  expect(readCount).toBe(seen)
})

test('leaving the page after the job ended says nothing more', async () => {
  reads = [[200, job('completed', { result: done })]]
  const { result, unmount } = renderHook(() => useTitleSearch(), { wrapper })
  await act(() => result.current('movie', 'm1'))
  await waitFor(() => expect(outcomes()).toHaveLength(1))
  unmount()
  await new Promise((r) => setTimeout(r, 10))
  expect(toast).not.toHaveBeenCalledWith(CONTINUES)
})
