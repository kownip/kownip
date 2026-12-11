import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { LibraryPage } from './LibraryPage'
import { acquisitionClient } from '../testAcquisition'

vi.mock('../adminChunk', () => ({ loadAdmin: () => Promise.resolve() }))

const films = { id: 'l1', name: 'Films', kind: 'movies', counts: { movies: 1 } }
const dune = { id: 'mv-dune', kind: 'movie', title: 'Dune', year: 2021, genres: ['Drama'] }
const duneMovie = { ...dune, library_id: 'l1', external_ids: {}, files: [{ id: 'f1', playable: true }] }

function Where() {
  const { pathname, search } = useLocation()
  return <output data-testid="where">{pathname + search}</output>
}

/** The library page for a signed-in user. Returns the fetch mock, to read what was sent. */
function page(admin: boolean, newClient = acquisitionClient) {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status })
    if (url.includes('/auth/me')) return json({ id: 'u', username: 'bo', display_name: '', is_admin: admin })
    if (url.endsWith('/libraries/l1/scan') && init?.method === 'POST') return json({ id: 'j1', kind: 'scan', promoted: false }, 202)
    if (url.includes('/movies/mv-dune')) return json(duneMovie)
    if (url.includes('/titles')) return json({ items: [dune], next_cursor: null })
    if (url.includes('/api/v1/libraries') && !url.includes('/collections')) return json({ items: [films] })
    return json({ items: [] })
  })
  vi.stubGlobal('fetch', fetchMock)
  render(
    <QueryClientProvider client={newClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider><MemoryRouter initialEntries={['/library/l1']}><ToastProvider>
        <Routes><Route path="library/:id" element={<LibraryPage />} /><Route path="*" element={null} /></Routes>
        <Where />
      </ToastProvider></MemoryRouter></AuthProvider>
    </QueryClientProvider>,
  )
  return fetchMock
}

beforeEach(() => vi.stubGlobal('scrollTo', vi.fn()))
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test("an admin finds Scan library and Library settings in the library's ⋯ menu, beside Pin", async () => {
  const fetchMock = page(true)
  fireEvent.click(await screen.findByRole('button', { name: 'Films actions' }))
  expect(screen.getByRole('menuitem', { name: 'Pin to Browse' })).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Pin Films' })).toBeNull()
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Scan library' }))
  await waitFor(() => expect(fetchMock.mock.calls.some(([url, init]) => String(url).endsWith('/libraries/l1/scan') && init?.method === 'POST')).toBe(true))
  expect(await screen.findByText('Scan started.')).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Films actions' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Library settings' }))
  await waitFor(() => expect(screen.getByTestId('where').textContent).toBe('/admin/library?edit=l1'))
})

test("a viewer's ⋯ menu has Pin but neither admin entry", async () => {
  page(false)
  fireEvent.click(await screen.findByRole('button', { name: 'Films actions' }))
  expect(screen.getByRole('menuitem', { name: 'Pin to Browse' })).toBeInTheDocument()
  expect(screen.queryByRole('menuitem', { name: 'Scan library' })).toBeNull()
  expect(screen.queryByRole('menuitem', { name: 'Library settings' })).toBeNull()
})

test("a poster's ⋯ holds the title page's More: the admin actions first, then File info and Download", async () => {
  page(true)
  const more = await screen.findByRole('button', { name: 'More actions for Dune' })
  expect(more.closest('a')).toBeNull() // beside the card's link, not inside it
  fireEvent.pointerEnter(more.closest('.lp-item')!) // loads the film, for its Download
  fireEvent.click(more)
  await waitFor(() => expect(screen.getAllByRole("menuitem").map((i) => i.textContent)).toContain("Download"))
  const labels = screen.getAllByRole('menuitem').map((item) => item.textContent)
  expect(labels[0]).toBe('Search Movie')
  expect(labels[1]).toBe('Manual Search…')
  expect(labels.slice(-2)).toEqual(['File info…', 'Download'])
})

test("without acquisition a poster's ⋯ has no search and no monitoring, and the list asks for no requested titles", async () => {
  const fetchMock = page(true, (config) => new QueryClient(config))
  const more = await screen.findByRole('button', { name: 'More actions for Dune' })
  fireEvent.pointerEnter(more.closest('.lp-item')!)
  fireEvent.click(more)
  await waitFor(() => expect(screen.getAllByRole('menuitem').map((i) => i.textContent)).toEqual(['Manage Files', 'History', 'Edit', 'Delete', 'File info…', 'Download']))
  expect(fetchMock.mock.calls.map(([url]) => String(url)).filter((url) => /requested=true|acquisition|monitoring|release/.test(url))).toEqual([])
})
