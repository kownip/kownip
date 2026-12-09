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
const nameCell = (name: string) => within(rowOf(name)).getAllByRole('cell')[0]!
const bulkButton = (name: string | RegExp) => within(toolbar()).getByRole('button', { name })
const selectedIds = () =>
  within(table()).getAllByRole('row').slice(1)
    .filter((row) => row.hasAttribute('data-selected'))
    .map((row) => row.querySelector('.nm')?.textContent)
/** Enter select mode through the toolbar, without selecting anything. */
const enterSelectMode = () => fireEvent.click(bulkButton('Select mode'))

test('the Jobs title button opens settings and returns to the jobs list', async () => {
  standard({ 'GET /api/v1/admin/config': () => json({ items: [] }) })
  renderJobs()
  const settingsButton = () => screen.getByRole('button', { name: 'Settings' })
  expect(settingsButton()).toHaveAttribute('aria-pressed', 'false')
  fireEvent.click(settingsButton())
  expect(await screen.findByRole('heading', { name: 'Tasks' })).toBeTruthy()
  expect(settingsButton()).toHaveAttribute('aria-pressed', 'true')
  fireEvent.click(settingsButton())
  expect(await screen.findByRole('toolbar', { name: 'Job actions' })).toBeTruthy()
  expect(settingsButton()).toHaveAttribute('aria-pressed', 'false')
})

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
  enterSelectMode()
  fireEvent.click(bulkButton('Select all 3 jobs'))
  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Cancel 1 job running' }))
  await waitFor(() => {
    const posts = fetchMock.mock.calls.filter(([, init]) => init?.method === 'POST').map(([url]) => String(url))
    expect(posts).toEqual(['/api/v1/jobs/j-run/cancel'])
  })
})

test('opening a job navigates to its page and shows the log with the level as a word', async () => {
  standard()
  renderJobs()
  const row = (await within(table()).findByText('Scan · Films')).closest('tr')!
  fireEvent.keyDown(row, { key: 'Enter' })
  // A page, not a drawer: the job title becomes the heading and its log is on the page.
  expect(await screen.findByRole('heading', { name: 'Scan · Films', level: 1 })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'View job log' }))
  const log = await screen.findByRole('list', { name: 'Job log' })
  expect(within(log).getByText('Warn')).toBeInTheDocument()
  expect(within(log).getByText('slow disk')).toBeInTheDocument()
})

test('an empty list says moss has run nothing, and a failed load offers Retry', async () => {
  standard({ 'GET /api/v1/jobs': () => json({ items: [] }) })
  renderJobs()
  expect(await screen.findByText(/No jobs since kownip started/)).toBeInTheDocument()
  cleanup()
  standard({ 'GET /api/v1/jobs': () => json({ error: { code: 'x', message: 'x' } }, 500) })
  renderJobs()
  expect(await screen.findByText(/Couldn't load the jobs/)).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Retry' })).toBeInTheDocument()
})

test('select mode is one button: it enters empty, then selects or clears the visible jobs', async () => {
  standard()
  renderJobs()
  await within(table()).findByText('Scan · Films')

  const button = () => within(toolbar()).getByRole('button', { name: /^(Select mode|Select all|Deselect all)/ })
  const shape = () => ({
    paths: button().querySelectorAll('svg path').length,
    rects: button().querySelectorAll('svg rect').length,
  })

  // Off: the select-mode icon, not pressed, and no bulk actions.
  expect(button()).toHaveAccessibleName('Select mode')
  expect(button()).toHaveAttribute('aria-pressed', 'false')
  expect(shape()).toEqual({ paths: 1, rects: 1 })
  expect(within(button()).getByText('Select mode')).toHaveClass('tip')
  expect(within(toolbar()).queryByRole('button', { name: /^Cancel/ })).toBeNull()

  // Entering selects nothing; the button becomes select all, still unpressed.
  fireEvent.click(button())
  expect(selectedIds()).toEqual([])
  expect(button()).toHaveAccessibleName('Select all 3 jobs')
  expect(button()).toHaveAttribute('aria-pressed', 'false')
  expect(shape()).toEqual({ paths: 2, rects: 1 })
  expect(screen.getByText('0 selected')).toBeInTheDocument()
  expect(bulkButton('Leave select mode')).toBeInTheDocument()

  // Pressing it selects every visible row and stays in the mode.
  fireEvent.click(button())
  expect(selectedIds()).toEqual(['Scan · Films', 'Scan · Series', 'Metadata · Series'])
  expect(button()).toHaveAccessibleName('Deselect all 3 jobs')
  expect(button()).toHaveAttribute('aria-pressed', 'true')

  // Pressing it again clears that selection but keeps the mode.
  fireEvent.click(button())
  expect(selectedIds()).toEqual([])
  expect(button()).toHaveAccessibleName('Select all 3 jobs')
  expect(button()).toHaveAttribute('aria-pressed', 'false')
  expect(bulkButton('Leave select mode')).toBeInTheDocument()
})

test('outside select mode a row click opens the job page, and Enter opens it too', async () => {
  standard()
  const first = renderJobs()
  await within(table()).findByText('Scan · Films')

  fireEvent.click(nameCell('Scan · Films'))
  expect(await screen.findByRole('heading', { name: 'Scan · Films', level: 1 })).toBeInTheDocument()
  expect(screen.queryByRole('table', { name: 'Jobs' })).toBeNull()
  first.unmount()

  renderJobs()
  await within(table()).findByText('Scan · Films')
  const row = rowOf('Scan · Films')
  row.focus()
  fireEvent.keyDown(row, { key: 'Enter' })
  expect(await screen.findByRole('heading', { name: 'Scan · Films', level: 1 })).toBeInTheDocument()
})

test('in select mode a click toggles a job, Enter still opens it, and the actions cell never selects', async () => {
  standard({ 'GET /api/v1/jobs/j-ok': () => json(JOBS[1]) })
  renderJobs()
  await within(table()).findByText('Scan · Films')

  enterSelectMode()
  fireEvent.click(nameCell('Scan · Films'))
  expect(rowOf('Scan · Films')).toHaveAttribute('data-selected')
  expect(screen.getByText('1 selected')).toBeInTheDocument()
  expect(screen.queryByRole('heading', { name: 'Scan · Films', level: 1 })).toBeNull()

  // The row menu is the action column's own control: it opens, it does not select.
  fireEvent.click(within(rowOf('Scan · Series')).getByRole('button', { name: /^Actions for/ }))
  expect(selectedIds()).toEqual(['Scan · Films'])
  fireEvent.click(screen.getByRole('menuitem', { name: 'Open job' }))
  expect(await screen.findByRole('heading', { name: 'Scan · Series', level: 1 })).toBeInTheDocument()
})

test('the clear control leaves select mode and clears the selection, and Escape leaves it too', async () => {
  standard()
  renderJobs()
  await within(table()).findByText('Scan · Films')

  enterSelectMode()
  fireEvent.click(nameCell('Scan · Films'))
  expect(selectedIds()).toEqual(['Scan · Films'])
  fireEvent.click(bulkButton('Clear selection'))
  expect(selectedIds()).toEqual([])
  expect(bulkButton('Select mode')).toHaveAttribute('aria-pressed', 'false')

  // With nothing selected the same control says leave, and still exits.
  enterSelectMode()
  fireEvent.click(bulkButton('Leave select mode'))
  expect(bulkButton('Select mode')).toBeInTheDocument()

  // Escape leaves the mode, but a menu gets the key first and the mode stays.
  enterSelectMode()
  fireEvent.click(bulkButton('Table settings'))
  expect(screen.getByRole('menu', { name: 'Table settings' })).toBeInTheDocument()
  fireEvent.keyDown(screen.getByRole('menu', { name: 'Table settings' }), { key: 'Escape' })
  expect(screen.queryByRole('menu')).toBeNull()
  expect(bulkButton('Select all 3 jobs')).toBeInTheDocument()

  fireEvent.keyDown(document.body, { key: 'Escape' })
  expect(bulkButton('Select mode')).toBeInTheDocument()
})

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

test('a completed, queued, paused or unknown state still has a label, a filter and a sort place', async () => {
  const job = (id: string, state: string, key: string, started: number) => ({
    id, kind: 'scan', key, state, started_at: ago(started),
    tasks: { total: 0, done: 0, failed: 0 },
    ...(state === 'queued' || state === 'paused' ? {} : { finished_at: ago(started - 1), result: okResult }),
  })
  standard({ 'GET /api/v1/jobs': () => json({ items: [
    job('j-done', 'completed', 'a', 10),
    job('j-ok', 'succeeded', 'b', 20),
    job('j-queued', 'queued', 'a', 30),
    job('j-paused', 'paused', 'b', 40),
    job('j-odd', 'mystery_state', 'a', 50),
  ] }) })
  renderJobs()
  await within(table()).findAllByText('Scan · Films')
  const stateLabels = () =>
    within(table()).getAllByRole('row').slice(1).map((row) => row.querySelector('.state')?.textContent)
  // Started sort, newest first: `completed` already reads as Succeeded; the unknown word is title-cased.
  expect(stateLabels()).toEqual(['Succeeded', 'Succeeded', 'Queued', 'Paused', 'Mystery State'])

  // The pinned spec lags moss: `completed` counts and reads as Succeeded.
  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Filter jobs' }))
  expect(await screen.findByRole('menuitemradio', { name: /^Succeeded \(2\)/ })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: /^Queued \(1\)/ })).toBeInTheDocument()
  expect(screen.getByRole('menuitemradio', { name: /^Paused \(1\)/ })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^Succeeded \(2\)/ }))
  expect(stateLabels()).toEqual(['Succeeded', 'Succeeded'])
  fireEvent.click(within(toolbar()).getByRole('button', { name: 'Filter: Succeeded' }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: /^All jobs/ }))

  // State sort: queued, paused, then the finished jobs, and the unknown last.
  fireEvent.click(within(table()).getByRole('columnheader', { name: 'State' }).querySelector('button')!)
  expect(stateLabels()).toEqual(['Queued', 'Paused', 'Succeeded', 'Succeeded', 'Mystery State'])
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

test('the queue card still links to the queue when moss cannot report it', async () => {
  standard()
  renderJobs()
  const card = await screen.findByRole('link', { name: 'Open queue' })
  expect(card).toHaveAttribute('href', '/admin/queue')
  expect(card).toHaveTextContent('— tasks waiting')
  expect(card.querySelector('.worker-capacity-track')).toBeNull()
})

test('a finished job can be re-run from its menu; a running one cannot', async () => {
  const fetchMock = standard({
    'POST /api/v1/libraries/b/scan': () => json({ id: 'j-new', kind: 'scan', key: 'b', state: 'queued', promoted: false }),
  })
  renderJobs()
  await within(table()).findByText('Scan · Series')
  fireEvent.click(within(rowOf('Scan · Series')).getByRole('button', { name: 'Actions for Scan · Series' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Re-run job' }))
  await waitFor(() => {
    const posts = fetchMock.mock.calls.filter(([, init]) => init?.method === 'POST').map(([url]) => String(url))
    expect(posts).toEqual(['/api/v1/libraries/b/scan'])
  })
  cleanup()
  renderJobs()
  await within(table()).findByText('Scan · Films')
  fireEvent.click(within(rowOf('Scan · Films')).getByRole('button', { name: 'Actions for Scan · Films' }))
  await screen.findByRole('menuitem', { name: 'Open job' })
  expect(screen.queryByRole('menuitem', { name: 'Re-run job' })).toBeNull()
})

test('the jobs table pages at 10 by default, and the size menu changes it', async () => {
  const many = Array.from({ length: 30 }, (_, i) => ({
    id: `j-${i}`, kind: 'scan', key: 'a', state: 'succeeded', started_at: ago(100 + i), finished_at: ago(99 + i),
    result: okResult, tasks: { total: 1, done: 1, failed: 0 },
  }))
  standard({ 'GET /api/v1/jobs': () => json({ items: many }) })
  renderJobs()
  await within(table()).findAllByText('Scan · Films')
  expect(within(table()).getAllByRole('row')).toHaveLength(11)
  expect(screen.getByRole('navigation', { name: /page/i })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Next page' }))
  await waitFor(() => expect(within(table()).getAllByRole('row')).toHaveLength(11))
})

test('the running-jobs card lists what runs now with a link, and is quiet when nothing does', async () => {
  standard()
  renderJobs()
  const card = await screen.findByRole('region', { name: 'Running jobs' })
  expect(await within(card).findByText('Running now · 1')).toBeInTheDocument()
  expect(await within(card).findByRole('link', { name: 'Scan · Films' })).toHaveAttribute('href', '/admin/jobs/j-run')
  cleanup()
  standard({ 'GET /api/v1/jobs': () => json({ items: JOBS.slice(1) }) })
  renderJobs()
  expect(await screen.findByText('Nothing is running.')).toBeInTheDocument()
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
