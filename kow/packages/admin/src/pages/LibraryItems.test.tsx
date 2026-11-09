import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const lib = (id: string, name: string, kind: 'movies' | 'shows') => ({
  id, name, kind, storage_type: 'local', root_path: `/media/${id}`, scan_interval_s: 0, created_at: '2024-01-01T00:00:00Z',
})
const movie = (n: number) => ({
  kind: 'movie', id: `m${n}`, title: `Movie ${n}`, year: 1990 + n, runtime_s: 5400 + n * 60, content_rating: 'PG', genres: [], playable: true,
  added_at: '2024-01-01T00:00:00Z', poster_url: `/images/movies/m${n}/poster`,
})

const requested: string[] = []

type PostHandler = () => Response | Promise<Response>

/** Stubs moss with a limit-aware titles endpoint for library `a` (numeric cursors), plus optional POST handlers. */
function serveWith(movies: unknown[], posts: Record<string, PostHandler> = {}) {
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input)
    const method = init?.method ?? 'GET'
    requested.push(url)
    const post = posts[`${method} ${url}`]
    if (post) return post()
    if (url.includes('/api/v1/libraries/a/titles')) {
      const params = new URLSearchParams(url.split('?')[1] ?? '')
      const limit = Number(params.get('limit') ?? '25')
      const start = Number(params.get('cursor') ?? '0')
      const slice = movies.slice(start, start + limit)
      const next = start + limit < movies.length ? String(start + limit) : null
      return json({ items: slice, next_cursor: next })
    }
    if (url.includes('/api/v1/libraries/b/titles')) {
      return json({ items: [{ kind: 'series', id: 's1', metadata_id: 'series-metadata-42', title: 'Show 1', year: 2013, content_rating: 'TV-PG', genres: [], playable: false, added_at: '2024-01-01T00:00:00Z' }], next_cursor: null })
    }
    if (url.endsWith('/api/v1/libraries')) return json({ items: [lib('a', 'Films', 'movies'), lib('b', 'Series', 'shows')] })
    if (url.includes('/api/v1/admin/dashboard')) return json({ library_counts: [{ library_id: 'a', movies: movies.length, files: movies.length, unprobed: 0, unmatched: 0 }] })
    return json({ items: [] })
  }))
}

function renderAt(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath(path)]}>
        <PagesMount />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

beforeEach(() => { requested.length = 0; localStorage.clear() })
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

test('a movies library shows every movie as a poster with year, runtime and rating', async () => {
  serveWith([movie(1), movie(2), movie(3)])
  renderAt('/libraries/a')

  expect(await screen.findByRole('heading', { name: 'Films', level: 1 })).toBeInTheDocument()
  const grid = await screen.findByRole('list', { name: 'Films movies' })
  expect(within(grid).getAllByRole('listitem')).toHaveLength(3)
  expect(within(grid).getByText('Movie 2')).toBeInTheDocument()
  expect(within(grid).getByText('1992 · 1 h 32 min · PG')).toBeInTheDocument()
  expect(grid.querySelector('img')).toHaveAttribute('src', '/images/movies/m1/poster')
  expect(screen.getByText('3 movies')).toBeInTheDocument()
  expect(document.querySelector('.crumb')).toHaveAttribute('href', '/admin/libraries')
  expect(screen.getByRole('button', { name: 'Scan library' })).toBeInTheDocument()
})

test('title refresh uses its linked metadata id and disables while pending', async () => {
  let finish!: (response: Response) => void
  let posts = 0
  serveWith([
    { ...movie(1), metadata_id: 'metadata-42' },
    { ...movie(2), metadata_id: 'metadata-43' },
  ], {
    'POST /api/v1/metadata/metadata-42/refresh': () => {
      posts++
      return new Promise<Response>(resolve => { finish = resolve })
    },
    'POST /api/v1/metadata/m1/refresh': () => { throw new Error('Used the movie id instead of its metadata id') },
  })
  renderAt('/libraries/a')
  const button = await screen.findByRole('button', { name: 'Refresh metadata for Movie 1' })
  expect(button).toBeEnabled()
  fireEvent.click(button)
  await waitFor(() => expect(posts).toBe(1))
  await waitFor(() => expect(button).toBeDisabled())
  expect(screen.getByRole('button', { name: 'Refresh metadata for Movie 2' })).toBeDisabled()
  fireEvent.click(button)
  expect(posts).toBe(1)
  finish(json({ queued: 1 }, 202))
  expect(await screen.findByText('Refresh queued.')).toBeInTheDocument()
  await waitFor(() => expect(button).toBeEnabled())
  expect(requested.filter(url => url.startsWith('/api/v1/metadata/'))).toEqual(['/api/v1/metadata/metadata-42/refresh'])
})

test.each([null, undefined])('an unlinked title (%s) cannot request a refresh', async metadata_id => {
  serveWith([{ ...movie(1), metadata_id }])
  renderAt('/libraries/a')
  const button = await screen.findByRole('button', { name: 'Refresh metadata for Movie 1' })
  expect(button).toBeDisabled()
  expect(button).toHaveAttribute('title', 'No linked metadata to refresh')
  fireEvent.click(button)
  expect(requested.some(url => url.startsWith('/api/v1/metadata/'))).toBe(false)
})

test('a refused title refresh shows the authorization error and allows retry', async () => {
  let posts = 0
  serveWith([{ ...movie(1), metadata_id: 'metadata-42' }], {
    'POST /api/v1/metadata/metadata-42/refresh': () => {
      posts++
      return json({ error: { code: 'forbidden', message: 'private server detail' } }, 403)
    },
  })
  renderAt('/libraries/a')
  const button = await screen.findByRole('button', { name: 'Refresh metadata for Movie 1' })
  fireEvent.click(button)
  expect(await screen.findByText('moss refused the request (forbidden).')).toBeInTheDocument()
  expect(screen.queryByText('Refresh queued.')).toBeNull()
  expect(screen.queryByText('private server detail')).toBeNull()
  await waitFor(() => expect(button).toBeEnabled())
  expect(posts).toBe(1)
})

test('a series refresh posts its linked metadata id rather than its series id', async () => {
  let posts = 0
  serveWith([], {
    'POST /api/v1/metadata/series-metadata-42/refresh': () => {
      posts++
      return json({ queued: 1 }, 202)
    },
  })
  renderAt('/libraries/b')
  const grid = await screen.findByRole('list', { name: 'Series series' })
  const button = within(grid).getByRole('button', { name: 'Refresh metadata for Show 1' })
  expect(button).toBeEnabled()
  fireEvent.click(button)
  expect(await screen.findByText('Refresh queued.')).toBeInTheDocument()
  expect(posts).toBe(1)
  expect(requested.filter(url => url.startsWith('/api/v1/metadata/'))).toEqual(['/api/v1/metadata/series-metadata-42/refresh'])
})

test('a show library lists series and marks those that cannot play yet', async () => {
  serveWith([])
  renderAt('/libraries/b')
  const grid = await screen.findByRole('list', { name: 'Series series' })
  expect(within(grid).getByText('Show 1')).toBeInTheDocument()
  expect(within(grid).getByText('2013 · TV-PG')).toBeInTheDocument()
  expect(within(grid).getByText('Not playable yet')).toBeInTheDocument()
})

test('a poster that fails to load falls back to the first letter', async () => {
  serveWith([movie(1)])
  renderAt('/libraries/a')
  const grid = await screen.findByRole('list', { name: 'Films movies' })
  fireEvent.error(grid.querySelector('img') as HTMLImageElement)
  await waitFor(() => expect(grid.querySelector('img')).toBeNull())
  expect(within(grid).getByText('M')).toBeInTheDocument()
})

test('an empty library says so, and an unknown id says it is not found', async () => {
  serveWith([])
  renderAt('/libraries/a')
  expect(await screen.findByText('This library has no movies yet. Scan it to find some.')).toBeInTheDocument()
  cleanup()
  renderAt('/libraries/zzz')
  expect(await screen.findByRole('heading', { name: 'Library not found' })).toBeInTheDocument()
})

test('the header search is sent to moss as q', async () => {
  serveWith([movie(1)])
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  const search = within(screen.getByRole('search')).getByRole('searchbox')
  fireEvent.change(search, { target: { value: 'dune' } })
  await waitFor(() => expect(requested.some((u) => u.includes('/titles') && u.includes('q=dune'))).toBe(true))
})

test('a library with more than a page has Previous and Next that follow the cursor', async () => {
  serveWith(Array.from({ length: 30 }, (_, n) => movie(n + 1)))
  renderAt('/libraries/a')
  const grid = await screen.findByRole('list', { name: 'Films movies' })
  expect(within(grid).getAllByRole('listitem')).toHaveLength(25)
  await screen.findByText('30 movies')
  const pager = screen.getByRole('navigation', { name: 'Films pages' })
  expect(within(pager).getByRole('button', { name: 'Previous' })).toBeDisabled()
  expect(within(pager).getByText(/^Page 1 of 2/)).toBeInTheDocument()

  fireEvent.click(within(pager).getByRole('button', { name: 'Next' }))
  await waitFor(() => expect(within(grid).getByText('Movie 26')).toBeInTheDocument())
  expect(within(grid).getAllByRole('listitem')).toHaveLength(5)
  expect(requested.some((u) => u.includes('cursor=25'))).toBe(true)
  expect(within(pager).getByRole('button', { name: 'Next' })).toBeDisabled()
  expect(within(pager).getByText(/^Page 2 of 2/)).toBeInTheDocument()

  fireEvent.click(within(pager).getByRole('button', { name: 'Previous' }))
  await waitFor(() => expect(within(grid).getByText('Movie 1')).toBeInTheDocument())
  expect(within(pager).getByText(/^Page 1/)).toBeInTheDocument()
})

test('a library that fits one page shows Page 1 of 1 without arrows', async () => {
  serveWith([movie(1), movie(2)])
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  const pager = screen.getByRole('navigation', { name: 'Films pages' })
  expect(pager).toHaveTextContent('Page 1 of 1')
  expect(within(pager).queryByRole('button')).toBeNull()
})

test('titles load 25 per page by default, and the size menu reads 25 per page', async () => {
  serveWith([movie(1)])
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  expect(requested.some((u) => u.includes('/titles') && u.includes('limit=25'))).toBe(true)
  expect(screen.getByRole('button', { name: '25 per page' })).toBeInTheDocument()
})

test('the page-size menu offers the five sizes and selects the current one', async () => {
  serveWith([movie(1), movie(2)])
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  fireEvent.click(screen.getByRole('button', { name: '25 per page' }))
  const menu = screen.getByRole('menu', { name: 'Titles per page' })
  const labels = within(menu).getAllByRole('menuitemradio').map((item) => item.textContent)
  expect(labels).toEqual(['25 per page', '50 per page', '100 per page', '200 per page', 'Unlimited'])
  expect(within(menu).getByRole('menuitemradio', { name: '25 per page' })).toHaveClass('selected')
})

test('choosing 50 per page resets to page 1 and sends limit 50', async () => {
  serveWith(Array.from({ length: 60 }, (_, n) => movie(n + 1)))
  renderAt('/libraries/a')
  const grid = await screen.findByRole('list', { name: 'Films movies' })
  expect(within(grid).getAllByRole('listitem')).toHaveLength(25)
  fireEvent.click(screen.getByRole('button', { name: 'Next' }))
  await waitFor(() => expect(within(grid).getByText('Movie 26')).toBeInTheDocument())

  fireEvent.click(screen.getByRole('button', { name: '25 per page' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: '50 per page' }))

  await waitFor(() => expect(within(grid).getByText('Movie 1')).toBeInTheDocument())
  expect(within(grid).getAllByRole('listitem')).toHaveLength(50)
  expect(requested.some((u) => u.includes('/titles') && u.includes('limit=50'))).toBe(true)
  expect(screen.getByRole('button', { name: '50 per page' })).toBeInTheDocument()
  await screen.findByText('60 movies')
  const pager = screen.getByRole('navigation', { name: 'Films pages' })
  expect(within(pager).getByRole('button', { name: 'Previous' })).toBeDisabled()
  expect(within(pager).getByText(/^Page 1 of 2/)).toBeInTheDocument()
})

test('Unlimited accumulates every cursor page and shows Page 1 of 1', async () => {
  serveWith(Array.from({ length: 250 }, (_, n) => movie(n + 1)))
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  fireEvent.click(screen.getByRole('button', { name: '25 per page' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Unlimited' }))

  const grid = screen.getByRole('list', { name: 'Films movies' })
  await waitFor(() => expect(grid.querySelectorAll('li')).toHaveLength(250))
  expect(screen.getByText('250 movies')).toBeInTheDocument()
  expect(screen.getByRole('navigation', { name: 'Films pages' })).toHaveTextContent('Page 1 of 1')
  expect(screen.getByRole('button', { name: 'Unlimited' })).toBeInTheDocument()
  expect(requested.filter((u) => u.includes('/titles') && u.includes('limit=200')).length).toBeGreaterThanOrEqual(2)
})

test('Unlimited that never ends hits the cap, says so, and offers a paged list', async () => {
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    requested.push(url)
    if (url.includes('/api/v1/libraries/a/titles')) {
      const params = new URLSearchParams(url.split('?')[1] ?? '')
      const cursor = Number(params.get('cursor') ?? '0')
      return json({ items: [movie(cursor + 1)], next_cursor: String(cursor + 1) })
    }
    if (url.endsWith('/api/v1/libraries')) return json({ items: [lib('a', 'Films', 'movies')] })
    if (url.includes('/api/v1/admin/dashboard')) return json({ library_counts: [{ library_id: 'a', movies: 1, files: 1, unprobed: 0, unmatched: 0 }] })
    return json({ items: [] })
  }))
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  fireEvent.click(screen.getByRole('button', { name: '25 per page' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Unlimited' }))

  const note = await screen.findByRole('status')
  expect(note).toHaveTextContent(/40,000 items/)
  fireEvent.click(within(note).getByRole('button', { name: 'Use a paged list' }))
  await waitFor(() => expect(screen.getByRole('button', { name: '200 per page' })).toBeInTheDocument())
})

test('while Unlimited walks, the header keeps the total, not the stale page count', async () => {
  const movies = Array.from({ length: 30 }, (_, n) => movie(n + 1))
  let resolveWalk: (value: Response) => void = () => {}
  const gate = new Promise<Response>((resolve) => { resolveWalk = resolve })
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    requested.push(url)
    if (url.includes('/api/v1/libraries/a/titles')) {
      const params = new URLSearchParams(url.split('?')[1] ?? '')
      const limit = Number(params.get('limit') ?? '25')
      if (limit === 200) return gate // the Unlimited walk hangs until we let it finish
      const start = Number(params.get('cursor') ?? '0')
      const slice = movies.slice(start, start + limit)
      const next = start + limit < movies.length ? String(start + limit) : null
      return json({ items: slice, next_cursor: next })
    }
    if (url.endsWith('/api/v1/libraries')) return json({ items: [lib('a', 'Films', 'movies')] })
    if (url.includes('/api/v1/admin/dashboard')) return json({ library_counts: [{ library_id: 'a', movies: 30, files: 30, unprobed: 0, unmatched: 0 }] })
    return json({ items: [] })
  }))
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  expect(screen.getByText('30 movies')).toBeInTheDocument()

  fireEvent.click(screen.getByRole('button', { name: '25 per page' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Unlimited' }))

  // The walk is in flight (the placeholder page of 25 stays), but the count is truthful, not stale.
  await waitFor(() => expect(requested.some((u) => u.includes('limit=200'))).toBe(true))
  expect(document.querySelectorAll('.poster-card')).toHaveLength(25)
  expect(screen.getByText('30 movies')).toBeInTheDocument()
  expect(screen.queryByText('25 movies')).toBeNull()

  // Once the walk finishes it settles to the accumulated count.
  resolveWalk(json({ items: movies, next_cursor: null }))
  await waitFor(() => expect(document.querySelectorAll('.poster-card')).toHaveLength(30))
  expect(screen.getByText('30 movies')).toBeInTheDocument()
})

test('the pager row holds both the pager and the size menu', async () => {
  serveWith(Array.from({ length: 30 }, (_, n) => movie(n + 1)))
  renderAt('/libraries/a')
  await screen.findByRole('list', { name: 'Films movies' })
  const row = document.querySelector('.pager-row')
  expect(row).toBeInTheDocument()
  expect(row?.querySelector('.pager')).toBeInTheDocument()
  expect(row?.querySelector('.pager-size')).toBeInTheDocument()
})

test('the scan button opens a confirmation and posts only on confirm', async () => {
  const posted: string[] = []
  serveWith([movie(1)], {
    'POST /api/v1/libraries/a/scan': () => {
      posted.push('scan')
      return json({ id: 'j1', state: 'running' }, 202)
    },
  })
  renderAt('/libraries/a')
  await screen.findByRole('heading', { name: 'Films', level: 1 })

  fireEvent.click(screen.getByRole('button', { name: 'Scan library' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Scan Films?' })
  expect(within(dialog).getByText(/Walks the library's folder/)).toBeInTheDocument()
  expect(posted).toEqual([])

  fireEvent.click(within(dialog).getByRole('button', { name: 'Scan' }))
  await waitFor(() => expect(posted).toEqual(['scan']))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
})

test('cancelling the scan confirmation sends nothing', async () => {
  const posted: string[] = []
  serveWith([movie(1)], {
    'POST /api/v1/libraries/a/scan': () => {
      posted.push('scan')
      return json({ id: 'j1' }, 202)
    },
  })
  renderAt('/libraries/a')
  await screen.findByRole('heading', { name: 'Films', level: 1 })
  fireEvent.click(screen.getByRole('button', { name: 'Scan library' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Scan Films?' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }))
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(posted).toEqual([])
})

test.each([
  ['scan', '/api/v1/libraries/a/scan', 'Scan library', 'Scan Films?', 'Scan'],
  ['metadata', '/api/v1/libraries/a/metadata/refresh', 'Refresh metadata', 'Refresh metadata for Films?', 'Refresh metadata'],
] as const)('an existing %s job is promoted and closes the dialog', async (_kind, path, trigger, title, action) => {
  let posts = 0
  serveWith([movie(1)], { [`POST ${path}`]: () => { posts++; return json({ id: 'j1', state: 'running', promoted: true }, 202) } })
  renderAt('/libraries/a')
  await screen.findByRole('heading', { name: 'Films', level: 1 })
  fireEvent.click(screen.getByRole('button', { name: trigger }))
  const dialog = await screen.findByRole('alertdialog', { name: title })
  expect(posts).toBe(0)
  fireEvent.click(within(dialog).getByRole('button', { name: action }))
  expect(await screen.findByText('Already running, moved to the front.')).toBeInTheDocument()
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
  expect(posts).toBe(1)
})

test('confirming a scan disables both buttons while it runs, then closes on success', async () => {
  let resolvePost: (value: Response) => void = () => {}
  const gate = new Promise<Response>((resolve) => { resolvePost = resolve })
  serveWith([movie(1)], {
    'POST /api/v1/libraries/a/scan': () => gate,
  })
  renderAt('/libraries/a')
  await screen.findByRole('heading', { name: 'Films', level: 1 })
  fireEvent.click(screen.getByRole('button', { name: 'Scan library' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Scan Films?' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Scan' }))

  await waitFor(() => expect(screen.getByRole('button', { name: 'Scanning…' })).toBeDisabled())
  expect(screen.getByRole('button', { name: 'Cancel' })).toBeDisabled()

  resolvePost(json({ id: 'j1', state: 'running' }, 202))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
})

test('confirming a refresh posts exactly one request and closes on success', async () => {
  const posted: string[] = []
  serveWith([movie(1)], {
    'POST /api/v1/libraries/a/metadata/refresh': () => {
      posted.push('refresh')
      return json({ id: 'j2', state: 'running' }, 202)
    },
  })
  renderAt('/libraries/a')
  await screen.findByRole('heading', { name: 'Films', level: 1 })
  fireEvent.click(screen.getByRole('button', { name: 'Refresh metadata' }))
  const dialog = await screen.findByRole('alertdialog', { name: 'Refresh metadata for Films?' })
  fireEvent.click(within(dialog).getByRole('button', { name: 'Refresh metadata' }))

  await waitFor(() => expect(posted).toEqual(['refresh']))
  await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull())
})
