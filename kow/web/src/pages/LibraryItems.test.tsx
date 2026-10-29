import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AppRoutes } from '../App'

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const lib = (id: string, name: string, kind: 'movies' | 'shows') => ({
  id, name, kind, storage_type: 'local', root_path: `/media/${id}`, scan_interval_s: 0, created_at: '2024-01-01T00:00:00Z',
})
const movie = (n: number) => ({
  kind: 'movie', id: `m${n}`, title: `Movie ${n}`, year: 1990 + n, runtime_s: 5400 + n * 60, content_rating: 'PG', genres: [], playable: true,
  added_at: '2024-01-01T00:00:00Z', poster_url: `/images/movies/m${n}/poster`,
})

const requested: string[] = []

function serve(movies: unknown[]) {
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    requested.push(url)
    if (url.includes('/api/v1/libraries/a/titles')) {
      // Two pages when the test gives more than 3 movies: the first three, then the rest.
      const second = url.includes('cursor=c2')
      return json(movies.length > 3
        ? { items: second ? movies.slice(3) : movies.slice(0, 3), next_cursor: second ? null : 'c2' }
        : { items: movies, next_cursor: null })
    }
    if (url.includes('/api/v1/libraries/b/titles')) {
      return json({ items: [{ kind: 'series', id: 's1', title: 'Show 1', year: 2013, content_rating: 'TV-PG', genres: [], playable: false, added_at: '2024-01-01T00:00:00Z' }], next_cursor: null })
    }
    if (url.endsWith('/api/v1/libraries')) return json({ items: [lib('a', 'Films', 'movies'), lib('b', 'Series', 'shows')] })
    if (url.endsWith('/api/v1/admin/dashboard')) return json({ library_counts: [{ library_id: 'a', movies: 3, files: 3, unprobed: 0, unmatched: 0 }] })
    return json({ items: [] })
  }))
}

function renderAt(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[path]}>
        <AppRoutes />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

beforeEach(() => { requested.length = 0; localStorage.clear() })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('a movies library shows every movie as a poster with year, runtime and rating', async () => {
  serve([movie(1), movie(2), movie(3)])
  renderAt('/libraries/a')

  expect(await screen.findByRole('heading', { name: 'Films', level: 1 })).toBeInTheDocument()
  const grid = await screen.findByRole('list', { name: 'Films movies' })
  expect(within(grid).getAllByRole('listitem')).toHaveLength(3)
  expect(within(grid).getByText('Movie 2')).toBeInTheDocument()
  expect(within(grid).getByText('1992 · 1 h 32 min · PG')).toBeInTheDocument()
  expect(grid.querySelector('img')).toHaveAttribute('src', '/images/movies/m1/poster')
  expect(screen.getByText('3 movies')).toBeInTheDocument()
  expect(document.querySelector('.crumb')).toHaveAttribute('href', '/libraries')
  expect(screen.getByRole('button', { name: 'Scan library' })).toBeInTheDocument()
})

test('a show library lists series and marks those that cannot play yet', async () => {
  serve([])
  renderAt('/libraries/b')
  const grid = await screen.findByRole('list', { name: 'Series series' })
  expect(within(grid).getByText('Show 1')).toBeInTheDocument()
  expect(within(grid).getByText('2013 · TV-PG')).toBeInTheDocument()
  expect(within(grid).getByText('Not playable yet')).toBeInTheDocument()
})

test('a poster that fails to load falls back to the first letter', async () => {
  serve([movie(1)])
  renderAt('/libraries/a')
  const grid = await screen.findByRole('list', { name: 'Films movies' })
  fireEvent.error(grid.querySelector('img') as HTMLImageElement)
  await waitFor(() => expect(grid.querySelector('img')).toBeNull())
  expect(within(grid).getByText('M')).toBeInTheDocument()
})

test('an empty library says so, and an unknown id says it is not found', async () => {
  serve([])
  renderAt('/libraries/a')
  expect(await screen.findByText('This library has no movies yet. Scan it to find some.')).toBeInTheDocument()
  cleanup()
  renderAt('/libraries/zzz')
  expect(await screen.findByRole('heading', { name: 'Library not found' })).toBeInTheDocument()
})

test('the header search is sent to moss as q', async () => {
  serve([movie(1)])
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  const search = within(screen.getByRole('search')).getByRole('searchbox')
  fireEvent.change(search, { target: { value: 'dune' } })
  await waitFor(() => expect(requested.some((u) => u.includes('/titles') && u.includes('q=dune'))).toBe(true))
})

test('a library with more than a page has Previous and Next that follow the cursor', async () => {
  serve([movie(1), movie(2), movie(3), movie(4), movie(5)])
  renderAt('/libraries/a')
  const grid = await screen.findByRole('list', { name: 'Films movies' })
  expect(within(grid).getAllByRole('listitem')).toHaveLength(3)
  const pager = screen.getByRole('navigation', { name: 'Films pages' })
  expect(within(pager).getByRole('button', { name: 'Previous' })).toBeDisabled()
  expect(within(pager).getByText(/^Page 1/)).toBeInTheDocument()

  fireEvent.click(within(pager).getByRole('button', { name: 'Next' }))
  await waitFor(() => expect(within(grid).getByText('Movie 4')).toBeInTheDocument())
  expect(within(grid).getAllByRole('listitem')).toHaveLength(2)
  expect(requested.some((u) => u.includes('cursor=c2'))).toBe(true)
  expect(within(pager).getByRole('button', { name: 'Next' })).toBeDisabled()
  expect(within(pager).getByText(/^Page 2/)).toBeInTheDocument()

  fireEvent.click(within(pager).getByRole('button', { name: 'Previous' }))
  await waitFor(() => expect(within(grid).getByText('Movie 1')).toBeInTheDocument())
  expect(within(pager).getByText(/^Page 1/)).toBeInTheDocument()
})

test('a library that fits one page has no pager', async () => {
  serve([movie(1), movie(2)])
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  expect(screen.queryByRole('navigation', { name: 'Films pages' })).toBeNull()
})
