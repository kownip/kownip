import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { useCatalogSearch } from './useCatalogSearch'

const wrapper = ({ children }: { children: ReactNode }) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>
}

let calls: ReturnType<typeof vi.fn>

beforeEach(() => {
  calls = vi.fn(async () =>
    new Response(JSON.stringify({
      items: [
        { kind: 'movie', id: 'm', title: 'Batman', subtitle: '1989 · Films', tier: 'title_prefix', matched: 'title' },
        { kind: 'episode', id: 'e', title: 'Bat Signal', subtitle: 'Gotham · S01E02', tier: 'title_prefix', matched: 'title', parent: { id: 's', title: 'Gotham' } },
        { kind: 'library', id: 'l', title: 'Bat Cave', subtitle: 'Library', tier: 'title_prefix', matched: 'title' },
        { kind: 'setting', id: 'x', title: 'Battery saver', subtitle: '', tier: 'title_prefix', matched: 'title' },
      ],
      next_cursor: null,
    }), { status: 200, headers: { 'Content-Type': 'application/json' } }),
  )
  vi.stubGlobal('fetch', calls)
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('an empty query asks moss nothing', async () => {
  const { result } = renderHook(() => useCatalogSearch('  '), { wrapper })
  await new Promise((r) => setTimeout(r, 250))
  expect(calls).not.toHaveBeenCalled()
  expect(result.current.titles).toEqual([])
  expect(result.current.loading).toBe(false)
})

test('hits are split into titles and libraries, unknown kinds dropped', async () => {
  const { result } = renderHook(() => useCatalogSearch('bat'), { wrapper })
  await waitFor(() => expect(result.current.titles).toHaveLength(2))
  expect(result.current.titles.map((h) => h.id)).toEqual(['m', 'e'])
  expect(result.current.libraries.map((h) => h.id)).toEqual(['l'])
  expect(result.current.exact).toBe(false)
  expect(String(calls.mock.calls.at(0)?.[0])).toContain('/api/v1/search?q=bat&limit=20')
})

test('typing is debounced into one request', async () => {
  const { rerender, result } = renderHook(({ q }) => useCatalogSearch(q), { wrapper, initialProps: { q: 'b' } })
  rerender({ q: 'ba' })
  rerender({ q: 'bat' })
  await waitFor(() => expect(result.current.titles).toHaveLength(2))
  expect(calls).toHaveBeenCalledTimes(1)
})
