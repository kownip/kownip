import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render, renderHook, waitFor } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { LibraryPage } from './LibraryPage'
import { useRecentTitles, type Library } from './model'
import { acquisitionClient } from '../testAcquisition'

const libs = [{ id: 'l1', name: 'Films', kind: 'movies', counts: { movies: 3 } }] as unknown as Library[]
const items = [
  { id: 't1', kind: 'movie', title: 'Dune', year: 2021, genres: [], available: true },
  { id: 't2', kind: 'movie', title: 'Arrival', year: 2016, genres: [], available: false },
  { id: 't3', kind: 'movie', title: 'Heat', year: 1995, genres: [] },
]
const client = () => acquisitionClient({ defaultOptions: { queries: { retry: false } } })

function stubFetch() {
  const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/auth/me')) return new Response(JSON.stringify({ id: 'u', username: 'bo', display_name: '', is_admin: false }), { status: 200 })
    if (url.includes('/titles')) return new Response(JSON.stringify({ items, next_cursor: null }), { status: 200 })
    if (url.includes('/api/v1/libraries') && !url.includes('/collections')) return new Response(JSON.stringify({ items: libs }), { status: 200 })
    return new Response(JSON.stringify({ items: [] }), { status: 200 })
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('the library page asks for requested titles and badges only those with available false', async () => {
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  const fetchMock = stubFetch()
  render(
    <QueryClientProvider client={client()}>
      <AuthProvider><MemoryRouter initialEntries={['/library/l1']}><ToastProvider>
        <Routes><Route path="library/:id" element={<LibraryPage />} /></Routes>
      </ToastProvider></MemoryRouter></AuthProvider>
    </QueryClientProvider>,
  )
  await waitFor(() => expect(document.querySelectorAll('.lp-grid .lp-card')).toHaveLength(3))
  const urls = fetchMock.mock.calls.map(([u]) => String(u)).filter((u) => u.includes('/api/v1/titles'))
  expect(urls.length).toBeGreaterThan(0)
  for (const u of urls) expect(u).toContain('requested=true')
  const flagged = [...document.querySelectorAll('.lp-card')].filter((c) => c.querySelector('.poster-flag'))
  expect(flagged).toHaveLength(1)
  expect(flagged[0]).toHaveTextContent('Arrival')
  expect(flagged[0]!.querySelector('.poster-flag')).toHaveTextContent('Requested')
})

test('the recent strip flags an unavailable title and nothing else', async () => {
  stubFetch()
  const wrapper = ({ children }: { children: React.ReactNode }) => <QueryClientProvider client={client()}>{children}</QueryClientProvider>
  const { result } = renderHook(() => useRecentTitles('l1', 10), { wrapper })
  await waitFor(() => expect(result.current.data).toBeDefined())
  expect(result.current.data!.map((p) => p.flag)).toEqual([undefined, 'Requested', undefined])
})
