import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { LibraryPage } from './LibraryPage'
import type { Library } from './model'

const libs = [{ id: 'l1', name: 'Films', kind: 'movies', counts: { movies: 1 } }, { id: 'l2', name: 'Anime', kind: 'shows', counts: { series: 1 } }] as unknown as Library[]
const titleUrls: string[] = []

beforeEach(() => {
  titleUrls.length = 0
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: false, media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/titles')) {
      titleUrls.push(url)
      return new Response(JSON.stringify({ items: [{ id: 't1', kind: 'series', title: 'Frieren', year: 2023, genres: [] }], next_cursor: null }), { status: 200 })
    }
    if (url.includes('/api/v1/libraries') && !url.includes('/collections')) return new Response(JSON.stringify({ items: libs }), { status: 200 })
    if (url.includes('/auth/me')) return new Response(JSON.stringify({ id: 'u', username: 'bo', display_name: '', is_admin: false }), { status: 200 })
    return new Response(JSON.stringify({ items: [] }), { status: 200 })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

async function open(path: string) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider><MemoryRouter initialEntries={[path]}><ToastProvider>
        <Routes><Route path="library/:id" element={<LibraryPage />} /></Routes>
      </ToastProvider></MemoryRouter></AuthProvider>
    </QueryClientProvider>,
  )
  await waitFor(() => expect(document.querySelector('.lp-grid .lp-card')).not.toBeNull())
}
const sortChoices = () => {
  fireEvent.click(screen.getByRole('button', { name: /^Sort by:/ }))
  return screen.getAllByRole('menuitemradio').map((i) => i.textContent)
}

test('a shows library offers the two episode sorts', async () => {
  await open('/library/l2')
  expect(sortChoices()).toEqual(['Title A–Z', 'Release year', 'Date added', 'Latest episode added', 'Latest episode aired', 'Rating'])
})

test('a movies library does not offer the episode sorts', async () => {
  await open('/library/l1')
  expect(sortChoices()).toEqual(['Title A–Z', 'Release year', 'Date added', 'Rating'])
})

test('an episode sort in the URL of a movies library falls back to Title A–Z', async () => {
  await open('/library/l1?sort=episode_aired_desc')
  expect(screen.getByRole('button', { name: /^Sort by:/ })).toHaveAccessibleName('Sort by: Title A–Z')
  expect(titleUrls.some((u) => u.includes('sort=title'))).toBe(true)
  expect(titleUrls.some((u) => u.includes('episode_'))).toBe(false)
})

test('Latest episode added asks moss for sort=episode_added_desc', async () => {
  await open('/library/l2')
  sortChoices()
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Latest episode added' }))
  await waitFor(() => expect(titleUrls.some((u) => u.includes('sort=episode_added_desc'))).toBe(true))
  expect(screen.getByRole('button', { name: /^Sort by:/ })).toHaveAccessibleName('Sort by: Latest episode added')
})
