// The search in the top bar: what picking a result does.
import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { ChromeProvider } from '../chrome'
import { tokensChrome } from '../TokensChrome'
import { TopNav } from './TopBar'

afterEach(() => { cleanup(); localStorage.clear(); vi.unstubAllGlobals() })

const HITS = [
  { kind: 'movie', id: 'd1', title: 'Dune: Part Two', subtitle: '2024', tier: 'other', matched: 'title', discovery: true, year: 2024 },
  { kind: 'movie', id: 'm1', title: 'Dune', subtitle: '2021 · Films', tier: 'exact', matched: 'title', library_id: 'l', library_name: 'Films' },
]

const Where = () => <output data-testid="where">{useLocation().pathname}</output>

async function search() {
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url)
    if (path.includes('/api/v1/auth/me')) return new Response(JSON.stringify({ id: 'u', username: 'bo', display_name: 'Bo', is_admin: false }))
    if (path.includes('/api/v1/search?')) return new Response(JSON.stringify({ items: HITS }))
    if (/\/api\/v1\/(requests|libraries)$/.test(path)) return new Response(JSON.stringify({ items: [] }))
    return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })
  }))
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter><ToastProvider><ChromeProvider value={tokensChrome}><TopNav /><Where /></ChromeProvider></ToastProvider></MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  fireEvent.click(screen.getByRole('button', { name: 'Search' }))
  fireEvent.change(await screen.findByRole('searchbox', { name: 'Search' }), { target: { value: 'dune' } })
}

test('a title that no library holds opens its request card in place, and closing it goes back to the Search button', async () => {
  await search()
  fireEvent.click(await screen.findByRole('button', { name: /^Dune: Part Two/ }))
  const card = await screen.findByRole('dialog', { name: 'Dune: Part Two' })
  expect(screen.queryByRole('searchbox', { hidden: true })).toBeNull()
  expect(screen.getByTestId('where')).toHaveTextContent(/^\/$/)
  fireEvent.click(within(card).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  expect(screen.getByRole('button', { name: 'Search' })).toHaveFocus()
})

test('a title in a library opens its page', async () => {
  await search()
  fireEvent.click(await screen.findByRole('button', { name: /^Dune2021/ }))
  expect(screen.getByTestId('where')).toHaveTextContent('/title/m1')
  expect(screen.queryByRole('dialog')).toBeNull()
})
