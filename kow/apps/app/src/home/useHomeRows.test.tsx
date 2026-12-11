import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { useHomeRows } from './useHomeRows'

const KEY = 'test-home-rows'
let client: QueryClient
const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>

const moss = (title: string) => ({ id: title, title, kind: 'movie', genres: [], playable: true })
const answer = (items: unknown[]) => new Response(JSON.stringify({ items, next_cursor: null }), { status: 200, headers: { 'Content-Type': 'application/json' } })

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  localStorage.clear()
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('a saved first page paints at once and the full row replaces it', async () => {
  const old = { id: 'Old', title: 'Old', year: 0, kind: 'movie', genres: [], hue: 0, meta: '' }
  localStorage.setItem(`kow.home.copy:${KEY}`, JSON.stringify({ v: 1, at: Date.now(), fixed: { just_added: [old] }, shelves: [], deferred: {} }))
  vi.stubGlobal('fetch', vi.fn(async (url: string) => String(url).includes('just_added') ? answer([moss('New'), moss('Newer')]) : answer([])))
  const { result } = renderHook(() => useHomeRows(KEY), { wrapper })
  expect(result.current.rows.map((r) => r.items.map((t) => t.id))).toEqual([['Old']])
  await waitFor(() => expect(result.current.rows[0]?.items.map((t) => t.id)).toEqual(['New', 'Newer']))
  expect(result.current.ready).toBe(true)
})

test('an empty row and a failed row stay hidden, and ready waits for both', async () => {
  vi.stubGlobal('fetch', vi.fn(async (url: string) => String(url).includes('just_added') ? answer([]) : new Response('{}', { status: 500 })))
  const { result } = renderHook(() => useHomeRows(KEY), { wrapper })
  expect(result.current.ready).toBe(false)
  await waitFor(() => expect(result.current.ready).toBe(true))
  expect(result.current.rows).toEqual([])
})

test('a rerender with the same answers returns the same rows object', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => answer([moss('A')])))
  const { result, rerender } = renderHook(() => useHomeRows(KEY), { wrapper })
  await waitFor(() => expect(result.current.ready).toBe(true))
  const before = result.current.rows
  rerender()
  expect(result.current.rows).toBe(before)
})
