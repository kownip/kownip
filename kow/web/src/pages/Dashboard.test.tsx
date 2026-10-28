import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AppRoutes } from '../App'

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
      <MemoryRouter initialEntries={['/dashboard']}>
        <AppRoutes />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const library = {
  id: 'l1', name: 'Films', kind: 'movies', storage_type: 'local',
  root_path: '/media/films', scan_interval_s: 0, created_at: '2026-01-01T00:00:00Z',
}

const counts = { library_id: 'l1', movies: 12, series: 0, episodes: 0, files: 14, unprobed: 2, unmatched: 3 }

const job = {
  id: 'j1', kind: 'scan', key: 'l1', state: 'succeeded', started_at: '2026-01-01T00:00:00Z',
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
  jobs: { running: 1, recent: [job] },
  activity: { dropped: 0, recent: [] },
  ...over,
})

const tile = (name: string) => screen.getByRole('group', { name })

test('shows tiles, libraries with counts, and jobs from one call', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(await within(libs).findByText('Films')).toBeInTheDocument()
  expect(within(libs).getByText('12 movies · 14 files')).toBeInTheDocument()
  expect(within(libs).getByText('2 not probed')).toBeInTheDocument()
  expect(within(libs).getByText('3 not matched')).toBeInTheDocument()
  expect(within(tile('Moss')).getByText('dev')).toBeInTheDocument()
  expect(within(tile('Uptime')).getByText('1h 1m')).toBeInTheDocument()
  expect(within(tile('Video files')).getByText('14')).toBeInTheDocument()
  const jobs = screen.getByRole('region', { name: 'Jobs' })
  expect(within(jobs).getByText('scan · Films')).toBeInTheDocument()
  expect(within(jobs).getByText('3 added, 0 removed, 0 failed')).toBeInTheDocument()
})

test('figures moss does not provide yet show as not available', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  await screen.findByText('Films')
  for (const name of ['Disk free', 'Library size', 'Metadata providers']) {
    expect(within(tile(name)).getByText('Not available yet')).toBeInTheDocument()
  }
})

test('playing now shows its columns and a not-available note, with no stream rows', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  const playing = await screen.findByRole('region', { name: 'Playing now' })
  for (const column of ['User', 'Watching', 'Mode', 'Client', 'Progress']) {
    expect(within(playing).getByRole('columnheader', { name: column })).toBeInTheDocument()
  }
  expect(
    within(playing).getByText(
      'Not available yet. Needs moss to report open streams (MOSS-REQUESTS.md, section 8).',
    ),
  ).toBeInTheDocument()
  // the header row plus the single dashed empty-state row, and no stream rows
  expect(within(playing).getAllByRole('row')).toHaveLength(2)
})

test('server load shows a ghost graph legend and a not-available note', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body()) })
  renderDashboard()
  const load = await screen.findByRole('region', { name: 'Server load' })
  expect(within(load).getByText('CPU usage')).toBeInTheDocument()
  expect(within(load).getByText('Bandwidth (media sent)')).toBeInTheDocument()
  expect(
    within(load).getByText(
      'Not available yet. Needs moss to keep a CPU and bandwidth history (MOSS-REQUESTS.md, section 9).',
    ),
  ).toBeInTheDocument()
})

test('counts use thousands separators', async () => {
  const big = { ...counts, movies: 12345, files: 123456, unprobed: 1200, unmatched: 3400 }
  stub({
    '/api/v1/admin/dashboard': () =>
      json(body({ library_counts: [big], jobs: { running: 1200, recent: [job] } })),
  })
  renderDashboard()
  await screen.findByText('Films')
  expect(within(tile('Running jobs')).getByText('1,200')).toBeInTheDocument()
  expect(within(tile('Video files')).getByText('123,456')).toBeInTheDocument()
  expect(within(tile('Not probed')).getByText('1,200')).toBeInTheDocument()
  expect(screen.getByText('12,345 movies · 123,456 files')).toBeInTheDocument()
  expect(screen.getByText('1,200 not probed')).toBeInTheDocument()
  expect(screen.getByText('3,400 not matched')).toBeInTheDocument()
})

test('a section listed as unavailable does not hide the rest', async () => {
  const b = body({ unavailable: ['library_counts'] })
  delete (b as Record<string, unknown>).library_counts
  stub({ '/api/v1/admin/dashboard': () => json(b) })
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(await within(libs).findByText('Counts unavailable')).toBeInTheDocument()
  expect(screen.getByRole('alert')).toHaveTextContent('Item counts could not be built.')
  for (const name of ['Video files', 'Not probed', 'Not matched']) {
    expect(within(tile(name)).getByText('—')).toBeInTheDocument()
    expect(within(tile(name)).getByText('Counts unavailable')).toBeInTheDocument()
  }
  expect(screen.getByText('scan · Films')).toBeInTheDocument()
})

test('libraries unavailable shows an error in the libraries panel only', async () => {
  const b = body({ unavailable: ['libraries'] })
  delete (b as Record<string, unknown>).libraries
  delete (b as Record<string, unknown>).library_counts
  stub({ '/api/v1/admin/dashboard': () => json(b) })
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(await within(libs).findByRole('alert')).toHaveTextContent('Libraries could not be loaded.')
  expect(within(screen.getByRole('region', { name: 'Jobs' })).getByText('scan · l1')).toBeInTheDocument()
})

test('an unhealthy database still renders the page', async () => {
  stub({ '/api/v1/admin/dashboard': () => json(body({ health: { status: 'unhealthy' } })) })
  renderDashboard()
  expect(await within(await screen.findByRole('group', { name: 'Database' })).findByText('Unhealthy')).toBeInTheDocument()
})

test('empty jobs are not reported as nothing ever ran', async () => {
  stub({
    '/api/v1/admin/dashboard': () => json(body({ libraries: [], library_counts: [], jobs: { running: 0, recent: [] } })),
  })
  renderDashboard()
  expect(await screen.findByText('No jobs since moss last started.')).toBeInTheDocument()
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
