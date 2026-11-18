import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { SearchPage } from './SearchPages'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function serve(online: () => Response, catalogItems: object[] = []) {
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/api/v1/search/online')) return online()
    if (url.includes('/api/v1/search?')) return new Response(JSON.stringify({ items: catalogItems }), { status: 200, headers: { 'Content-Type': 'application/json' } })
    if (url.includes('/api/v1/auth/me')) {
      return new Response(JSON.stringify({ id: 'u', username: 'bob', display_name: '', is_admin: false }), { status: 200 })
    }
    return new Response('{}', { status: 200 })
  }))
}

function page(q: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[`/search?q=${q}`]}>
          <ToastProvider>
            <Routes><Route path="search" element={<SearchPage />} /></Routes>
          </ToastProvider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test('online results show whether a title is in a library', async () => {
  serve(() => new Response(JSON.stringify({
    items: [
      { kind: 'movie', id: 'd1', title: 'Dune: Part Two', subtitle: '2024 · Not in your libraries', tier: 'other', matched: 'title', discovery: true, poster_url: 'https://img.example/p.jpg' },
      { kind: 'movie', id: 'm1', title: 'Dune', subtitle: '2021 · Films', tier: 'other', matched: 'title', library_id: 'l', library_name: 'Films' },
    ],
    providers: [{ name: 'tmdb', ok: true, cached: false, results: 2 }],
  }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
  page('dune')
  expect(await screen.findByText('Dune: Part Two')).toBeTruthy()
  expect(screen.getByText('In Films')).toBeTruthy()
  expect(screen.getByText('2024 · Not in your libraries')).toBeTruthy()
  expect(document.querySelector('img.sr-poster')?.getAttribute('src')).toBe('https://img.example/p.jpg')
})

test('a rate limit is explained with its wait', async () => {
  serve(() => new Response(JSON.stringify({ error: { code: 'rate_limited', message: 'slow down' } }),
    { status: 429, headers: { 'Content-Type': 'application/json', 'Retry-After': '42' } }))
  page('dune')
  expect(await screen.findByText('Too many online searches. Try again in 42 seconds.')).toBeTruthy()
})

test('full search includes catalog and online results without duplicates', async () => {
  const hit = { kind: 'movie', id: 'd1', title: 'Dune', subtitle: '2021', discovery: true }
  serve(() => new Response(JSON.stringify({ items: [hit, { ...hit, id: 'd2', title: 'Dune: Part Two' }], providers: [] }),
    { status: 200, headers: { 'Content-Type': 'application/json' } }), [hit])
  page('dune')
  expect(await screen.findByText('Dune: Part Two')).toBeTruthy()
  expect(screen.getAllByText('Dune')).toHaveLength(1)
})
