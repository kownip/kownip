import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

function stub(routes: Record<string, () => Response>) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      const handler = routes[String(url).split('?')[0] ?? '']
      return handler ? handler() : json({ error: { code: 'not_found', message: 'x' } }, 404)
    }),
  )
}

function renderDashboard() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath('/dashboard')]}>
        <PagesMount />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const library = {
  id: 'l1', name: 'Films', kind: 'movies', storage_type: 'local',
  root_path: '/media/films', scan_interval_s: 0, created_at: '2026-01-01T00:00:00Z',
  last_scan_at: '2026-01-01T00:00:00Z',
}

const counts = { library_id: 'l1', movies: 12, series: 0, seasons: 0, episodes: 0, files: 14, unprobed: 0, unmatched: 0, size_bytes: 0 }

const job = {
  id: 'j1', kind: 'scan', key: 'l1', state: 'succeeded', started_at: '2026-01-01T00:00:00Z',
  tasks: { total: 3, done: 3, failed: 0 },
  // a finished job keeps its last progress; the result must win
  progress: { phase: 'cleaning', found: 3, to_probe: 3, probed: 3 },
  result: { found: 3, added: 3, updated: 0, unchanged: 0, restored: 0, removed: 0, purged: 0, failed: [] },
}

const body = (over: Record<string, unknown> = {}) => ({
  generated_at: '2026-01-01T00:00:00Z',
  unavailable: [],
  health: { status: 'ok' },
  server: { version: 'dev', spec_version: '0.6.0', uptime_s: 3700, started_at: '2026-01-01T00:00:00Z' },
  libraries: [library],
  library_counts: [counts],
  jobs: { running: 0, paused: 0, queued: 0, recent: [job] },
  activity: { dropped: 0, recent: [] },
  ...over,
})

const tile = (name: string) => screen.getByRole('group', { name })
const region = (name: string) => screen.getByRole('region', { name })

test('the status band shows database, moss version and spec, uptime and the age of the data', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  const status = await screen.findByRole('region', { name: 'Server' })
  expect(within(status).getByText('Database healthy')).toBeInTheDocument()
  expect(within(status).getByText('dev')).toBeInTheDocument()
  expect(within(status).getByText('0.6.0')).toBeInTheDocument()
  expect(within(status).getByText('1h 1m')).toBeInTheDocument()
  expect(screen.getByText(/^Updated /)).toBeInTheDocument()
})

test('a healthy server with nothing wrong says so once, with no attention rows', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  const attention = await screen.findByRole('region', { name: 'Needs attention' })
  expect(within(attention).getByText('Nothing needs attention.')).toBeInTheDocument()
  expect(within(attention).queryAllByRole('listitem')).toHaveLength(0)
})

test('a failed job and failed scan files are attention rows that link to the job', async () => {
  const failed = { ...job, id: 'j2', state: 'failed', error: 'disk gone', progress: undefined, result: undefined }
  const partial = {
    ...job,
    id: 'j3',
    result: { ...job.result, failed: [{ path: '/media/films/a.mkv', message: 'unreadable' }] },
  }
  stub({
    '/api/v1/admin/dashboard': () => json(body({ jobs: { running: 0, paused: 0, queued: 0, recent: [failed, partial] } })),
  })
  renderDashboard()
  const attention = await screen.findByRole('region', { name: 'Needs attention' })
  const failedRow = within(attention).getByRole('link', { name: /Scan · Films failed: disk gone/ })
  expect(failedRow).toHaveAttribute('href', '/admin/jobs/j2')
  const scanRow = within(attention).getByRole('link', { name: /1 files failed in Scan · Films/ })
  expect(scanRow).toHaveAttribute('href', '/admin/jobs/j3')
  expect(within(attention).queryByText('Nothing needs attention.')).not.toBeInTheDocument()
})

test('unprobed and unmatched items are attention rows that link to the library', async () => {
  const c = { ...counts, unprobed: 2, unmatched: 3 }
  stub({ '/api/v1/admin/dashboard': () => json(body({ library_counts: [c] })) })
  renderDashboard()
  const attention = await screen.findByRole('region', { name: 'Needs attention' })
  expect(within(attention).getByRole('link', { name: /2 not probed in Films/ })).toHaveAttribute('href', '/library/l1')
  expect(within(attention).getByRole('link', { name: /3 not matched in Films/ })).toHaveAttribute('href', '/library/l1')
})

test('libraries and recent jobs link to their pages', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(await within(libs).findByRole('link', { name: 'Films' })).toHaveAttribute('href', '/library/l1')
  expect(within(libs).getByText('12 movies · 14 files')).toBeInTheDocument()
  const jobs = region('Recent jobs')
  expect(within(jobs).getByRole('link', { name: 'Scan · Films' })).toHaveAttribute('href', '/admin/jobs/j1')
  expect(within(jobs).getByText('3 added, 0 removed, 0 failed')).toBeInTheDocument()
})

test('long lists stop at a few rows and link to the full page', async () => {
  const many = Array.from({ length: 8 }, (_, n) => ({ ...library, id: `m${n}`, name: `Lib ${n}` }))
  const manyCounts = many.map((l) => ({ ...counts, library_id: l.id }))
  const manyJobs = Array.from({ length: 7 }, (_, n) => ({ ...job, id: `r${n}`, key: 'm0' }))
  stub({
    '/api/v1/admin/dashboard': () => json(body({ libraries: many, library_counts: manyCounts, jobs: { running: 0, paused: 0, queued: 0, recent: manyJobs } })),
  })
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(within(libs).getAllByRole('link', { name: /^Lib / })).toHaveLength(6)
  expect(within(libs).getByRole('link', { name: 'All 8 libraries' })).toHaveAttribute('href', '/admin/library')
  const jobs = region('Recent jobs')
  expect(within(jobs).getAllByRole('link', { name: /^Scan · Lib 0/ })).toHaveLength(5)
  expect(within(jobs).getByRole('link', { name: 'All jobs' })).toHaveAttribute('href', '/admin/jobs')
})

test('recent activity shows eight events and says how many are not shown', async () => {
  const events = Array.from({ length: 10 }, (_, n) => ({
    time: `2024-01-01T12:${String(n).padStart(2, '0')}:00Z`, type: 'request', file_id: `f${n}`, duration_ms: n,
  }))
  stub({
    '/api/v1/admin/dashboard': () => json(body({ activity: { dropped: 3, recent: events } })),
  })
  renderDashboard()
  const activity = await screen.findByRole('region', { name: 'Recent activity' })
  expect(within(activity).getAllByRole('listitem')).toHaveLength(8)
  expect(within(activity).getByText('2 more events not shown here.')).toBeInTheDocument()
  expect(within(activity).getByText('3 older events dropped.')).toBeInTheDocument()
})

test('a running job shows the shared progress bar and links to the job', async () => {
  const running = {
    ...job, id: 'j9', state: 'running', result: undefined,
    tasks: { total: 4, done: 2, failed: 0 },
    progress: { phase: 'probing', found: 10, to_probe: 4, probed: 2 },
  }
  stub({
    '/api/v1/admin/dashboard': () => json(body({ jobs: { running: 1, paused: 0, queued: 0, recent: [running] } })),
  })
  renderDashboard()
  const panel = await screen.findByRole('region', { name: 'Running jobs' })
  expect(within(panel).getByRole('link', { name: 'Scan · Films' })).toHaveAttribute('href', '/admin/jobs/j9')
  expect(within(panel).getByRole('progressbar', { name: 'Scan · Films progress' })).toHaveAttribute('aria-valuenow', '50')
  expect(within(panel).getByText('2 of 4')).toBeInTheDocument()
})

test('with no running job the panel says so', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  expect(within(await screen.findByRole('region', { name: 'Running jobs' })).getByText('No job is running.')).toBeInTheDocument()
})

test('totals are four figures and the rest of moss waits in one dashed panel', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  await screen.findByText('Films')
  expect(within(tile('Video files')).getByText('14')).toBeInTheDocument()
  expect(within(tile('Not probed')).getByText('0')).toBeInTheDocument()
  expect(within(tile('Not matched')).getByText('0')).toBeInTheDocument()
  expect(within(tile('Running jobs')).getByText('0')).toBeInTheDocument()
  const na = region('Not available from kownip yet')
  expect(within(na).getByText('Server load (CPU and bandwidth)').closest('li')).toHaveTextContent('Not available yet')
  // sections moss did not send leave no panel behind
  expect(screen.queryByRole('region', { name: 'Playing now' })).not.toBeInTheDocument()
  expect(screen.queryByRole('region', { name: 'Resources' })).not.toBeInTheDocument()
  expect(screen.queryByRole('region', { name: 'Metadata providers' })).not.toBeInTheDocument()
  expect(within(tile('Queued jobs')).getByText('0')).toBeInTheDocument()
})

test('size, queued jobs, resources, providers and streams show what moss sent', async () => {
  const sized = { ...counts, size_bytes: 2 * 1024 ** 3 }
  stub({
    '/api/v1/admin/dashboard': () =>
      json(body({
        library_counts: [sized],
        jobs: { running: 0, queued: 2, paused: 0, recent: [job] },
        resources: {
          memory: { alloc_bytes: 50 * 1024 ** 2, sys_bytes: 100 * 1024 ** 2 },
          data_dir: { free_bytes: 10 * 1024 ** 3, total_bytes: 100 * 1024 ** 3 },
          library_roots: [{ library_id: 'l1', readable: true }],
        },
        metadata_providers: [{ name: 'tmdb', configured: true }],
        streams: {
          active: 2, transcodes: 1,
          items: [
            { id: 's1', user: { id: 'u1', name: 'Ada' }, client: { name: 'Web' }, item: { id: 'm1', kind: 'movie', title: 'Heat', year: 1995 }, started_at: '2026-01-01T00:00:00Z', last_seen_at: '2026-01-01T00:00:00Z', idle: false, mode: 'remux' },
            { id: 's2', user: { id: 'u2', name: 'Bo' }, item: { id: 'e1', kind: 'episode', title: 'Pilot', series_title: 'Lost', season: 1, episode: 1 }, started_at: '2026-01-01T00:00:00Z', last_seen_at: '2026-01-01T00:00:00Z', idle: true, mode: 'transcode' },
          ],
        },
      })),
  })
  renderDashboard()
  await screen.findByText('Films')
  expect(within(tile('Library size')).getByText('2.0 GB')).toBeInTheDocument()
  expect(within(tile('Queued jobs')).getByText('2')).toBeInTheDocument()
  const resources = region('Resources')
  expect(within(resources).getByText('Data disk free').closest('div')).toHaveTextContent('10.0 GB')
  expect(within(resources).getByText('Memory').closest('div')).toHaveTextContent('50.0 MB')
  const providers = region('Metadata providers')
  expect(within(providers).getByText('tmdb').closest('li')).toHaveTextContent('Configured')
  const streams = region('Playing now')
  expect(within(streams).getByText('2 open · 1 transcoding')).toBeInTheDocument()
  expect(within(streams).getByText('Heat (1995)').closest('li')).toHaveTextContent('Ada · WebDirect play')
  expect(within(streams).getByText('Lost S1E1').closest('li')).toHaveTextContent('Idle')
})

test('without its jobs the page still renders: the tiles and panels say so and the attention list names the gap', async () => {
  const withoutJobs = body({ unavailable: ['jobs'], jobs: undefined }) // JSON leaves an undefined field out, as moss does
  stub({ '/api/v1/admin/dashboard': () => json(withoutJobs) })
  renderDashboard()
  await screen.findByText('Films')
  expect(within(tile('Running jobs')).getByText('—')).toBeInTheDocument()
  expect(within(tile('Queued jobs')).getByText('Jobs unavailable')).toBeInTheDocument()
  expect(within(region('Running jobs')).getByRole('alert')).toHaveTextContent('Jobs could not be loaded.')
  expect(within(region('Recent jobs')).getByRole('alert')).toHaveTextContent('Jobs could not be loaded.')
  expect(within(region('Needs attention')).getByText('Jobs could not be read')).toBeInTheDocument()
  expect(within(tile('Video files')).getByText('14')).toBeInTheDocument()
})

test('an unreadable root, an unconfigured provider and a missing section need attention', async () => {
  stub({
    '/api/v1/admin/dashboard': () =>
      json(body({
        unavailable: ['streams'],
        resources: { library_roots: [{ library_id: 'l1', readable: false }] },
        metadata_providers: [{ name: 'tmdb', configured: false }],
      })),
  })
  renderDashboard()
  const attention = await screen.findByRole('region', { name: 'Needs attention' })
  expect(within(attention).getByRole('link', { name: /root folder of Films cannot be read/ })).toHaveAttribute('href', '/library/l1')
  expect(within(attention).getByRole('link', { name: /Metadata provider tmdb is not configured/ })).toHaveAttribute('href', '/admin/settings')
  expect(within(attention).getByText('Active streams could not be read')).toBeInTheDocument()
})

test('counts use thousands separators', async () => {
  const big = { ...counts, movies: 12345, files: 123456, unprobed: 1200, unmatched: 3400 }
  stub({
    '/api/v1/admin/dashboard': () =>
      json(body({ library_counts: [big], jobs: { running: 1200, paused: 0, queued: 0, recent: [job] } })),
  })
  renderDashboard()
  await screen.findByText('Films')
  expect(within(tile('Running jobs')).getByText('1,200')).toBeInTheDocument()
  expect(within(tile('Video files')).getByText('123,456')).toBeInTheDocument()
  expect(within(tile('Not probed')).getByText('1,200')).toBeInTheDocument()
  expect(screen.getByText('12,345 movies · 123,456 files')).toBeInTheDocument()
  expect(screen.getByRole('link', { name: /1,200 not probed in Films/ })).toBeInTheDocument()
  expect(screen.getByRole('link', { name: /3,400 not matched in Films/ })).toBeInTheDocument()
})

test('missing library counts keep the page and are never reported as nothing to attend', async () => {
  const b = body({ unavailable: ['library_counts'] })
  delete (b as Record<string, unknown>).library_counts
  stub({ '/api/v1/admin/dashboard': () => json(b) })
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(await within(libs).findByText('Counts unavailable')).toBeInTheDocument()
  expect(within(libs).getByRole('alert')).toHaveTextContent('Item counts could not be built.')
  const attention = region('Needs attention')
  expect(within(attention).getByText(/Library counts could not be read/)).toBeInTheDocument()
  expect(within(attention).queryByText('Nothing needs attention.')).not.toBeInTheDocument()
  for (const name of ['Video files', 'Not probed', 'Not matched']) {
    expect(within(tile(name)).getByText('—')).toBeInTheDocument()
    expect(within(tile(name)).getByText('Counts unavailable')).toBeInTheDocument()
  }
  expect(screen.getByRole('link', { name: 'Scan · Films' })).toBeInTheDocument()
})

test('libraries unavailable shows an error in the libraries panel and in attention, and the jobs still render', async () => {
  const b = body({ unavailable: ['libraries', 'library_counts'] })
  delete (b as Record<string, unknown>).libraries
  delete (b as Record<string, unknown>).library_counts
  stub({ '/api/v1/admin/dashboard': () => json(b) })
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(await within(libs).findByRole('alert')).toHaveTextContent('Libraries could not be loaded.')
  expect(within(region('Needs attention')).getByText('The library list could not be loaded')).toBeInTheDocument()
  // without the library list a job keeps its id rather than claiming its library was removed
  expect(within(region('Recent jobs')).getByRole('link', { name: 'Scan · l1' })).toBeInTheDocument()
})

test('an unhealthy database is a failed status and an attention row', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body({ health: { status: 'unhealthy' } })) })
  renderDashboard()
  expect(await screen.findByText('Database unhealthy')).toBeInTheDocument()
  expect(within(region('Needs attention')).getByText('Database is not answering')).toBeInTheDocument()
})

test('empty jobs are not reported as nothing ever ran', async () => {
  stub({
    '/api/v1/admin/dashboard': () => json(body({ libraries: [], library_counts: [], jobs: { running: 0, paused: 0, queued: 0, recent: [] } })),
  })
  renderDashboard()
  expect(await screen.findByText('No recent jobs.')).toBeInTheDocument()
  expect(within(region('Libraries')).getByText('No libraries yet.')).toBeInTheDocument()
})

test('the loading state is a skeleton of the page, not a bare word', async () => {
  vi.stubGlobal('fetch', vi.fn(() => new Promise<Response>(() => {})))
  renderDashboard()
  const loading = screen.getByRole('status', { name: 'Loading the dashboard' })
  expect(loading).toHaveAttribute('aria-busy', 'true')
  expect(screen.queryByText(/Loading…/)).not.toBeInTheDocument()
})

test('an unreachable moss shows one error', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('network') }))
  renderDashboard()
  expect(await screen.findByRole('alert')).toHaveTextContent('Could not load the dashboard: unreachable')
})

test('a 500 without an error code reads as HTTP 500', async () => {
  stub({ '/api/v1/admin/dashboard': () => json({ error: { message: 'boom' } }, 500) })
  renderDashboard()
  expect(await screen.findByRole('alert')).toHaveTextContent('Could not load the dashboard: HTTP 500')
})
