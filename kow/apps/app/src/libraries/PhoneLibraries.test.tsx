import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { PhoneLibraries } from './PhoneLibraries'
import { LibraryPage } from './LibraryPage'
import type { Library, Server } from './model'

const lib = (id: string, name: string, kind: 'movies' | 'shows', n: number) => ({ id, name, kind, counts: kind === 'movies' ? { movies: n } : { series: n } }) as unknown as Library
const local: Server = { id: 'local', name: 'Den', host: 'den.lan:8080', online: true }
const other: Server = { id: 'cabin', name: 'Cabin', host: 'cabin.lan', online: true }
const libs = [lib('l1', 'Films', 'movies', 12), lib('l2', 'Anime', 'shows', 2)]

function Where() {
  const { pathname, search } = useLocation()
  return <output data-testid="where">{pathname + search}</output>
}
const where = () => screen.getByTestId('where').textContent

function list(servers: Server[], serverId?: string) {
  render(
    <MemoryRouter initialEntries={['/library']}>
      <Routes><Route path="*" element={<PhoneLibraries servers={servers} libs={libs} serverId={serverId} isPinned={() => false} onPin={vi.fn()} onInfo={vi.fn()} />} /></Routes>
      <Where />
    </MemoryRouter>,
  )
}

beforeEach(() => vi.stubGlobal('scrollTo', vi.fn()))
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('one server: its libraries at once, under its name, with a type icon, the count, a … and no chevron', () => {
  list([local])
  const group = screen.getByRole('region', { name: 'Libraries on Den' })
  expect(within(group).getByRole('heading')).toHaveTextContent('Denden.lan:8080')
  const anime = within(group).getByRole('link', { name: /Anime/ })
  expect(anime).toHaveTextContent('2 series')
  expect(anime.querySelector('.plb-chevron')).toBeNull()
  expect(within(group).getByRole('button', { name: 'Anime actions' })).toBeInTheDocument()
  expect(within(group).queryByRole('button', { name: /^Pin/ })).toBeNull() // the pin is in the … menu
  fireEvent.click(anime)
  expect(where()).toBe('/library/l2')
  fireEvent.click(within(group).getByRole('button', { name: 'Anime actions' }))
  expect(screen.getAllByRole('menuitem').map((i) => i.textContent)).toEqual(['Get info…', 'Pin to Browse']) // no Open library: a tap on the row opens it
})

test('two servers: the servers first, and a server opens its libraries', () => {
  list([local, other])
  const servers = screen.getByRole('region', { name: 'Servers' })
  expect(within(servers).getAllByRole('link').map((a) => a.textContent)).toEqual([expect.stringContaining('Den'), expect.stringContaining('Cabin')])
  expect(within(servers).getAllByRole('link')[0]!.querySelector('.plb-chevron')).toBeNull()
  fireEvent.click(within(servers).getAllByRole('link')[0]!)
  expect(where()).toBe('/library?scope=local')
  cleanup()
  list([local, other], 'local')
  expect(screen.getByRole('region', { name: 'Libraries on Den' })).toBeInTheDocument()
})

test('a library page at phone width: a poster grid and one Sort and filter chip that opens a sheet', async () => {
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/api/v1/libraries') && !url.includes('/titles') && !url.includes('/collections')) return new Response(JSON.stringify({ items: libs }), { status: 200 })
    if (url.includes('/titles')) return new Response(JSON.stringify({ items: [{ id: 't1', kind: 'movie', title: 'Dune', year: 2021, genres: ['Drama'] }], next_cursor: null }), { status: 200 })
    if (url.includes('/auth/me')) return new Response(JSON.stringify({ id: 'u', username: 'bo', display_name: '', is_admin: false }), { status: 200 })
    return new Response(JSON.stringify({ items: [] }), { status: 200 })
  }))
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider><MemoryRouter initialEntries={['/library/l1']}><ToastProvider>
        <Routes><Route path="library/:id" element={<LibraryPage />} /></Routes>
      </ToastProvider></MemoryRouter></AuthProvider>
    </QueryClientProvider>,
  )
  await waitFor(() => expect(document.querySelector('.lp-grid .lp-card')).not.toBeNull())
  expect(screen.queryByRole('searchbox', { name: /Find in/ })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /Title A–Z/ }))
  const sheet = await screen.findByRole('dialog', { name: 'Sort and filter' })
  expect(within(sheet).getByRole('button', { name: 'Title A–Z' })).toHaveAttribute('aria-pressed', 'true')
  expect(within(sheet).getByRole('button', { name: 'Rating' })).toBeInTheDocument()
})
