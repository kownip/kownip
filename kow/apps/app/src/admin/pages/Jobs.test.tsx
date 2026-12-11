import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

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
    tasks: { total: 10, done: 4, failed: 0 },
    progress: { phase: 'probing', found: 10, to_probe: 10, probed: 4 },
  },
  { id: 'j-ok', kind: 'scan', key: 'b', state: 'succeeded', started_at: ago(30), finished_at: ago(29), result: okResult, tasks: { total: 5, done: 5, failed: 0 } },
  { id: 'j-bad', kind: 'metadata', key: 'b', state: 'failed', started_at: ago(60), finished_at: ago(59), error: 'provider unreachable', tasks: { total: 1, done: 0, failed: 1 } },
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
    'GET /api/v1/admin/schedules': () => json({ items: [] }),
    'GET /api/v1/jobs/j-run': () => json(JOBS[0]),
    'GET /api/v1/jobs/j-run/logs': () => json({
      items: [{ seq: 1, time: ago(2), level: 'warn', message: 'slow disk' }], next: 1, dropped: 0,
    }),
    ...extra,
  })

function renderJobs() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath('/jobs')]}>
        <PagesMount />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const table = () => screen.getByRole('table', { name: 'Jobs' })
const toolbar = () => screen.getByRole('toolbar', { name: 'Job actions' })
const rowOf = (name: string) => within(table()).getByText(name).closest('tr')!
const bulkButton = (name: string | RegExp) => within(toolbar()).getByRole('button', { name })
const selectedIds = () =>
  within(table()).getAllByRole('row').slice(1)
    .filter((row) => row.hasAttribute('data-selected'))
    .map((row) => row.querySelector('.nm')?.textContent)
/** Enter select mode through the toolbar, without selecting anything. */
const enterSelectMode = () => fireEvent.click(bulkButton('Select mode'))

test('at phone width the select-mode button behaves exactly as on desktop', async () => {
  vi.stubGlobal('matchMedia', (query: string) => ({
    matches: query.includes('max-width: 860px'),
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  }))
  standard()
  renderJobs()
  await within(table()).findByText('Scan · Films')

  // No phone-only switch: one press enters with nothing selected, the next selects all.
  enterSelectMode()
  expect(bulkButton('Select all 3 jobs')).toHaveAttribute('aria-pressed', 'false')
  fireEvent.click(bulkButton('Select all 3 jobs'))
  expect(selectedIds()).toHaveLength(3)
  expect(bulkButton('Deselect all 3 jobs')).toHaveAttribute('aria-pressed', 'true')
})

test('a long press on a row enters select mode and selects that row', async () => {
  standard()
  renderJobs()
  await within(table()).findByText('Scan · Films')

  vi.useFakeTimers()
  try {
    const row = rowOf('Scan · Films')
    fireEvent.pointerDown(row, { pointerType: 'touch', clientX: 10, clientY: 10 })
    act(() => { vi.advanceTimersByTime(450) })
    expect(rowOf('Scan · Films')).toHaveAttribute('data-selected')
    expect(selectedIds()).toEqual(['Scan · Films'])
    expect(bulkButton('Select all 3 jobs')).toBeInTheDocument()
  } finally {
    vi.useRealTimers()
  }
})

test('the queue card shows the scheduler at a glance and links to the queue page', async () => {
  standard({
    'GET /api/v1/admin/queue': () => json({
      lanes: [{ name: 'workers', used: 3, capacity: 8 }], pending: { idle: 0, background: 4, normal: 1, requested: 0 }, running: 3, running_tasks: [],
    }),
  })
  renderJobs()
  const card = await screen.findByRole('link', { name: 'Open queue' })
  expect(card).toHaveAttribute('href', '/admin/queue')
  expect(await within(card).findByText('1 normal · 4 background')).toBeInTheDocument()
  expect(card).toHaveTextContent('Workers busy3 / 8')
  expect(card).toHaveTextContent('3 tasks running')
  expect(card).toHaveTextContent('5 tasks waiting')
  expect(card.querySelectorAll('.worker-capacity-track > span')).toHaveLength(8)
  expect(card.querySelectorAll('.worker-capacity-track > [data-busy]')).toHaveLength(3)
})

test('the Scheduled section lists the timers, and Run now reads the jobs list again', async () => {
  let jobsCalls = 0
  standard({
    'GET /api/v1/jobs': () => { jobsCalls++; return json({ items: JOBS }) },
    'GET /api/v1/admin/schedules': () => json({ items: [
      { id: 'wanted.rss', label: 'RSS sync', scope: 'server', schedule: '6h0m0s', cadence_s: 21600, last_run: null, next_run: null, runs_as_task: true },
    ] }),
    'POST /api/v1/admin/schedules/wanted.rss/run': () => json({ jobs: [{ job_id: 'j-run', promoted: true }] }, 202),
  })
  renderJobs()
  const section = await screen.findByRole('region', { name: 'Scheduled' })
  expect(await within(section).findByText('RSS sync')).toBeInTheDocument()
  await within(table()).findByText('Scan · Films')
  const before = jobsCalls
  fireEvent.click(within(section).getByRole('button', { name: 'Run now: RSS sync' }))
  expect(await within(section).findByRole('link', { name: 'Open job' })).toHaveAttribute('href', '/admin/jobs/j-run')
  await waitFor(() => expect(jobsCalls).toBeGreaterThan(before))
})
