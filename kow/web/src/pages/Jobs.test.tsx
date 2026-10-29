import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AppRoutes } from '../App'

beforeEach(() => {
  localStorage.clear()
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const ago = (minutes: number) => new Date(Date.now() - minutes * 6e4).toISOString()

const lib = (id: string, name: string) => ({
  id, name, kind: 'movies', storage_type: 'local', root_path: `/media/${id}`,
  scan_interval_s: 21600, created_at: '2026-01-01T00:00:00Z',
})
const okResult = { found: 5, added: 3, updated: 1, unchanged: 1, restored: 0, removed: 0, purged: 0, failed: [] }

const JOBS = [
  {
    id: 'j-run', kind: 'scan', key: 'a', state: 'running', started_at: ago(2),
    progress: { phase: 'probing', found: 10, to_probe: 10, probed: 4 },
  },
  { id: 'j-ok', kind: 'scan', key: 'b', state: 'succeeded', started_at: ago(30), finished_at: ago(29), result: okResult },
  { id: 'j-bad', kind: 'metadata', key: 'b', state: 'failed', started_at: ago(60), finished_at: ago(59), error: 'provider unreachable' },
]

function stub(routes: Record<string, () => Response>) {
  const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0] ?? ''
    const handler = routes[`${init?.method ?? 'GET'} ${path}`]
    return handler?.() ?? json({ error: { code: 'not_found', message: 'x' } }, 404)
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

const standard = (extra: Record<string, () => Response> = {}) =>
  stub({
    'GET /api/v1/libraries': () => json({ items: [lib('a', 'Films'), lib('b', 'Series')] }),
    'GET /api/v1/jobs': () => json({ items: JOBS }),
    'GET /api/v1/jobs/j-run/logs': () => json({
      items: [{ seq: 1, time: ago(2), level: 'warn', message: 'slow disk' }], next: 1, dropped: 0,
    }),
    ...extra,
  })

function renderJobs() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/jobs']}>
        <AppRoutes />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const table = () => screen.getByRole('table', { name: 'Jobs' })
const toolbar = () => screen.getByRole('toolbar', { name: 'Job actions' })

test('the Jobs nav item opens the page and lists each job with its library', async () => {
  standard()
  renderJobs()
  const nav = screen.getByRole('navigation', { name: 'Main' })
  expect(within(nav).getByRole('link', { name: 'Jobs' })).toHaveAttribute('aria-current', 'page')
  expect(await within(table()).findByText('Scan · Films')).toBeInTheDocument()
  expect(within(table()).getByText('Metadata · Series')).toBeInTheDocument()
  expect(screen.getByText('3 jobs · 1 running')).toBeInTheDocument()
  expect(within(table()).getAllByText('provider unreachable').length).toBeGreaterThan(0)
})

test('the filter menu narrows the list to failed jobs', async () => {
  standard()
  renderJobs()
  await within(table()).findByText('Scan · Films')
  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Filter jobs' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: /^Failed/ }))
  expect(within(table()).queryByText('Scan · Films')).not.toBeInTheDocument()
  expect(within(table()).getByText('Metadata · Series')).toBeInTheDocument()
})

test('cancelling a selection only sends the running jobs', async () => {
  const fetchMock = standard({
    'POST /api/v1/jobs/j-run/cancel': () => json({ ...JOBS[0], state: 'canceled', finished_at: ago(0) }),
  })
  renderJobs()
  await within(table()).findByText('Scan · Films')
  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Select all 3 jobs' }))
  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Cancel 1 job running' }))
  await waitFor(() => {
    const posts = fetchMock.mock.calls.filter(([, init]) => init?.method === 'POST').map(([url]) => String(url))
    expect(posts).toEqual(['/api/v1/jobs/j-run/cancel'])
  })
})

test('opening a job shows its log with the level as a word', async () => {
  standard()
  renderJobs()
  const row = (await within(table()).findByText('Scan · Films')).closest('tr')!
  fireEvent.keyDown(row, { key: 'Enter' })
  const dialog = await screen.findByRole('dialog', { name: 'Scan · Films' })
  const log = await within(dialog).findByRole('list', { name: 'Job log' })
  expect(within(log).getByText('Warn')).toBeInTheDocument()
  expect(within(log).getByText('slow disk')).toBeInTheDocument()
})

test('an empty list says moss has run nothing, and a failed load offers Retry', async () => {
  standard({ 'GET /api/v1/jobs': () => json({ items: [] }) })
  renderJobs()
  expect(await screen.findByText(/No jobs since moss started/)).toBeInTheDocument()
  cleanup()
  standard({ 'GET /api/v1/jobs': () => json({ error: { code: 'x', message: 'x' } }, 500) })
  renderJobs()
  expect(await screen.findByText(/Couldn't load jobs/)).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument()
})
