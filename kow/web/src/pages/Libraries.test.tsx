import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AppRoutes } from '../App'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const notFound = () => json({ error: { code: 'not_found', message: 'x' } }, 404)

const lib = (id: string, name: string, extra: object = {}) => ({
  id, name, kind: 'movies', storage_type: 'local', root_path: `/media/${id}`,
  scan_interval_s: 21600, created_at: '2026-01-01T00:00:00Z', ...extra,
})
const hoursAgo = (h: number) => new Date(Date.now() - h * 36e5).toISOString()

const scanJob = (key: string, result: object, extra: object = {}) => ({
  id: `job-${key}`, kind: 'scan', key, state: 'succeeded',
  started_at: hoursAgo(2), finished_at: hoursAgo(1.9), result, ...extra,
})
const okResult = { found: 5, added: 5, updated: 0, unchanged: 0, restored: 0, removed: 0, purged: 0, failed: [] }

function stub(routes: Record<string, () => Response>) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => (routes[String(url).split('?')[0] ?? '']?.() ?? notFound())),
  )
}

function renderLibraries() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/libraries']}>
        <AppRoutes />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const failedScan = scanJob('b', {
  ...okResult, added: 2, failed: [{ path: 'Dune (2021).mkv', message: 'failed to identify the file format' }],
})

function standard() {
  stub({
    '/api/v1/libraries': () => json({ items: [
      lib('a', 'Films', { last_scan_at: hoursAgo(1.9) }),
      lib('b', 'Series', { kind: 'shows', last_scan_at: hoursAgo(1.9) }),
      lib('c', 'Home videos'),
    ] }),
    '/api/v1/jobs': () => json({ items: [
      scanJob('a', okResult), failedScan,
    ] }),
    '/api/v1/libraries/a/scan': () => json(scanJob('a', okResult)),
    '/api/v1/libraries/b/scan': () => json(failedScan),
    '/api/v1/libraries/c/scan': notFound,
  })
}

test('lists libraries with their last scan result and state', async () => {
  standard()
  renderLibraries()
  const table = await screen.findByRole('table')
  const films = (await within(table).findByRole('button', { name: 'Films' })).closest('tr')!
  expect(within(films).getByText('Scanned')).toBeInTheDocument()
  expect(within(films).getByText('6 h')).toBeInTheDocument()
  const series = within(table).getByRole('button', { name: 'Series' }).closest('tr')!
  expect(within(series).getByText('Failed files')).toBeInTheDocument()
  const home = within(table).getByRole('button', { name: 'Home videos' }).closest('tr')!
  expect(within(home).getByText('Not scanned yet')).toBeInTheDocument()
})

test('the failed-files panel opens on the library with failures and follows the selection', async () => {
  standard()
  renderLibraries()
  const panel = await screen.findByRole('region', { name: 'Failed files in the last Series scan' })
  expect(await within(panel).findByText('Dune (2021).mkv')).toBeInTheDocument()
  expect(within(panel).getByText('failed to identify the file format')).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Films' }))
  const films = await screen.findByRole('region', { name: 'Failed files in the last Films scan' })
  expect(within(films).getByText('The last Films scan had no failed files.')).toBeInTheDocument()
})

test('tabs filter the table and show counts', async () => {
  standard()
  renderLibraries()
  await screen.findByRole('button', { name: 'Home videos' })
  expect(screen.getByRole('tab', { name: /Not scanned/ })).toHaveTextContent('1')
  fireEvent.click(screen.getByRole('tab', { name: /Failed files/ }))
  const table = screen.getByRole('table')
  expect(within(table).getByRole('button', { name: 'Series' })).toBeInTheDocument()
  expect(within(table).queryByRole('button', { name: 'Films' })).toBeNull()
})

test('a running job marks its library as running and shows progress', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [lib('a', 'Films', { last_scan_at: hoursAgo(3) })] }),
    '/api/v1/jobs': () => json({ items: [{
      id: 'j', kind: 'scan', key: 'a', state: 'running', started_at: hoursAgo(0.1),
      progress: { phase: 'probing', found: 40, to_probe: 10, probed: 4 },
    }] }),
    '/api/v1/libraries/a/scan': notFound,
  })
  renderLibraries()
  expect(await screen.findByText('Scanning')).toBeInTheDocument()
  const jobs = screen.getByRole('region', { name: 'Jobs' })
  expect(await within(jobs).findByText('40 files found · 4 of 10 probed')).toBeInTheDocument()
})

test('moss unreachable on first load shows an error with a retry', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('network') }))
  renderLibraries()
  expect(await screen.findByText("Couldn't load libraries. Is moss running?")).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument()
})

test('no libraries shows the empty state', async () => {
  stub({
    '/api/v1/libraries': () => json({ items: [] }),
    '/api/v1/jobs': () => json({ items: [] }),
  })
  renderLibraries()
  expect(await screen.findByText(/moss reports no libraries/)).toBeInTheDocument()
  await waitFor(() => expect(screen.getByText('No jobs since moss started.')).toBeInTheDocument())
})

test('the header search filters by name and path', async () => {
  standard()
  renderLibraries()
  await screen.findByRole('button', { name: 'Films' })
  fireEvent.change(within(screen.getByRole('search')).getByRole('searchbox'), { target: { value: '/media/c' } })
  const table = screen.getByRole('table')
  expect(within(table).queryByRole('button', { name: 'Films' })).toBeNull()
  expect(within(table).getByRole('button', { name: 'Home videos' })).toBeInTheDocument()
})
