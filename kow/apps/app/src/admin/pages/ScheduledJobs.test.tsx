import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { adminPath } from '../router'
import { ScheduledJobs } from './ScheduledJobs'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const failure = (status: number, code: string, message: string) => json({ error: { code, message } }, status)

const NOW = new Date('2026-12-09T12:00:00')
const SCHEDULES = [
  { id: 'downloads.refresh', label: 'Download queue refresh', scope: 'server', schedule: '1m0s', cadence_s: 60, last_run: new Date('2026-12-09T11:59:00').toISOString(), next_run: new Date('2026-12-09T12:00:00').toISOString(), runs_as_task: true },
  { id: 'wanted.rss', label: 'RSS sync', scope: 'server', schedule: '6h0m0s', cadence_s: 21600, last_run: null, next_run: new Date('2026-12-09T14:00:00').toISOString(), runs_as_task: true },
  { id: 'export.nfs', label: 'NFS export', scope: 'server', schedule: 'manual', cadence_s: null, last_run: null, next_run: null, runs_as_task: false },
  { id: 'export.mount', label: 'Library mount', scope: 'server', schedule: 'manual', cadence_s: null, last_run: null, next_run: null, next_run_reason: 'mount is off', runs_as_task: true },
  { id: 'export.strm', label: '.strm export', scope: 'server', schedule: '1h0m0s', cadence_s: 3600, last_run: null, next_run: null, runs_as_task: true },
  { id: 'lib-1', label: 'Scan: Films', scope: 'library', library_id: 'lib-1', schedule: '0 3 * * *', cadence_s: null, last_run: null, next_run: new Date('2026-12-10T03:00:00').toISOString(), runs_as_task: true },
]

function view(run: (id: string) => Response | Promise<Response>) {
  const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0] ?? ''
    if ((init?.method ?? 'GET') === 'GET' && path === '/api/v1/admin/schedules') return json({ items: SCHEDULES })
    const hit = /^\/api\/v1\/admin\/schedules\/([^/]+)\/run$/.exec(path)
    if (init?.method === 'POST' && hit) return run(decodeURIComponent(hit[1]!))
    return failure(404, 'not_found', 'x')
  })
  vi.stubGlobal('fetch', fetchMock)
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={[adminPath('/jobs')]}><ScheduledJobs now={NOW} /></MemoryRouter>
    </QueryClientProvider>,
  )
  return fetchMock
}

const rowOf = async (label: string) => (await screen.findByText(label)).closest('li')!
const runPosts = (fetchMock: ReturnType<typeof view>) =>
  fetchMock.mock.calls.filter(([url, init]) => String(url).endsWith('/run') && init?.method === 'POST')

test('lists each schedule with how often, last run and next run', async () => {
  view(() => json({ jobs: [] }, 202))
  const rss = await rowOf('RSS sync')
  expect(within(rss).getByText('Every 6 hours')).toBeInTheDocument()
  expect(within(rss).getByText('Today 14:00')).toBeInTheDocument()
  const queue = await rowOf('Download queue refresh')
  expect(within(queue).getByText('Every minute')).toBeInTheDocument()
  expect(within(queue).getByText('Today 11:59')).toBeInTheDocument()
})

test('a schedule that never ran says so', async () => {
  view(() => json({ jobs: [] }, 202))
  expect(within(await rowOf('RSS sync')).getByText('Not run since kownip started')).toBeInTheDocument()
})

test('a schedule with no next run says none is planned, with the reason', async () => {
  view(() => json({ jobs: [] }, 202))
  expect(within(await rowOf('NFS export')).getByText('None planned')).toBeInTheDocument()
  expect(within(await rowOf('Library mount')).getByText('None planned (mount is off)')).toBeInTheDocument()
})

test('only a schedule that runs as a job has Run now', async () => {
  view(() => json({ jobs: [] }, 202))
  expect(within(await rowOf('RSS sync')).getByRole('button', { name: 'Run now: RSS sync' })).toBeInTheDocument()
  expect(within(await rowOf('NFS export')).queryByRole('button')).toBeNull()
})

test('Run now shows the job it started, with a link to its page', async () => {
  const fetchMock = view(() => json({ jobs: [{ job_id: 'job-9', promoted: false }] }, 202))
  const row = await rowOf('RSS sync')
  fireEvent.click(within(row).getByRole('button', { name: 'Run now: RSS sync' }))
  expect(await within(row).findByRole('status')).toHaveTextContent('Started.')
  expect(within(row).getByRole('link', { name: 'Open job' })).toHaveAttribute('href', '/admin/jobs/job-9')
  expect(runPosts(fetchMock).map(([url]) => url)).toEqual(['/api/v1/admin/schedules/wanted.rss/run'])
  // The jobs list and the schedules are asked for again.
  await waitFor(() => expect(fetchMock.mock.calls.filter(([url]) => String(url) === '/api/v1/admin/schedules').length).toBeGreaterThan(1))
})

test('a run that raises a job already active says so; one that starts several links each', async () => {
  view((id) => id === 'wanted.rss'
    ? json({ jobs: [{ job_id: 'job-1', promoted: true }] }, 202)
    : json({ jobs: [{ job_id: 'job-2', promoted: false }, { job_id: 'job-3', promoted: false }] }, 202))
  const rss = await rowOf('RSS sync')
  fireEvent.click(within(rss).getByRole('button', { name: 'Run now: RSS sync' }))
  expect(await within(rss).findByText('Already running, moved to the front.')).toBeInTheDocument()
  const scan = await rowOf('Scan: Films')
  fireEvent.click(within(scan).getByRole('button', { name: 'Run now: Scan: Films' }))
  expect(await within(scan).findByRole('link', { name: 'Open job 2' })).toHaveAttribute('href', '/admin/jobs/job-3')
})

test.each([
  ['not_runnable', 'The schedule starts no job; it is a listener such as the NFS export.'],
  ['export_off', 'The .strm export is off; turn on KOWNIP_EXPORT_STRM_ENABLED first.'],
])('a refused run (409 %s) shows the server\'s message and links nothing', async (code, message) => {
  view(() => failure(409, code, message))
  const row = await rowOf('.strm export')
  fireEvent.click(within(row).getByRole('button', { name: 'Run now: .strm export' }))
  expect(await within(row).findByRole('alert')).toHaveTextContent(message)
  expect(within(row).queryByRole('link')).toBeNull()
  expect(within(row).getByRole('button', { name: 'Run now: .strm export' })).toBeEnabled()
})

test('a run that cannot reach the server says so, and can be tried again', async () => {
  view(() => { throw new TypeError('Failed to fetch') })
  const row = await rowOf('RSS sync')
  fireEvent.click(within(row).getByRole('button', { name: 'Run now: RSS sync' }))
  expect(await within(row).findByRole('alert')).toHaveTextContent("Can't reach the server")
  expect(within(row).getByRole('button', { name: 'Run now: RSS sync' })).toBeEnabled()
})
