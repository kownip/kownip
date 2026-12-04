import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { LibrariesPage } from './LibrariesPage'
import type { Library } from './model'

const libs = [{ id: 'l1', name: 'Films', kind: 'movies', counts: { movies: 1 } }, { id: 'l2', name: 'Anime', kind: 'shows', counts: { series: 1 } }] as unknown as Library[]

beforeEach(() => {
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} })
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/titles')) return new Response(JSON.stringify({ items: [], next_cursor: null }), { status: 200 })
    if (url.includes('/api/v1/libraries') && !url.includes('/collections')) return new Response(JSON.stringify({ items: libs }), { status: 200 })
    if (url.includes('/auth/me')) return new Response(JSON.stringify({ id: 'u', username: 'bo', display_name: '', is_admin: false }), { status: 200 })
    return new Response(JSON.stringify({ items: [] }), { status: 200 })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); localStorage.clear() })

test('the libraries page shows every library as a shelf and offers no other view', async () => {
  // A view chosen before Shelves became the only one is ignored.
  localStorage.setItem('kow.libraries.view', JSON.stringify('table'))
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider><MemoryRouter initialEntries={['/library']}><ToastProvider>
        <Routes><Route path="library" element={<LibrariesPage />} /></Routes>
      </ToastProvider></MemoryRouter></AuthProvider>
    </QueryClientProvider>,
  )
  expect(await screen.findByRole('region', { name: 'Films' })).toBeInTheDocument()
  expect(screen.getByRole('region', { name: 'Anime' })).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /^View/ })).toBeNull()
  expect(screen.queryByRole('table')).toBeNull()
})

test.each(['/library', '/library?scope=local'])('%s opens with every shelf folded', async (path) => {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider><MemoryRouter initialEntries={[path]}><ToastProvider>
        <Routes><Route path="library" element={<LibrariesPage />} /></Routes>
      </ToastProvider></MemoryRouter></AuthProvider>
    </QueryClientProvider>,
  )
  expect(await screen.findByRole('button', { name: 'Show Films' })).toHaveAttribute('aria-expanded', 'false')
  expect(screen.getByRole('button', { name: 'Show Anime' })).toHaveAttribute('aria-expanded', 'false')
  expect(screen.queryByRole('button', { name: /^Hide / })).toBeNull()
})
