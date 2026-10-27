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

test('shows each source, and one failing source does not hide the others', async () => {
  stub({
    '/healthz': () => json({ status: 'ok' }),
    '/api/v1/libraries': () => json({ items: [library] }),
    '/api/v1/jobs': () =>
      json({
        items: [{
          id: 'j1', kind: 'scan', key: 'l1', state: 'succeeded', started_at: '2026-01-01T00:00:00Z',
          // a finished job keeps its last progress; the result must win
          progress: { phase: 'cleaning', found: 3, to_probe: 3, probed: 3 },
          result: { found: 3, added: 3, updated: 0, unchanged: 0, restored: 0, removed: 0, purged: 0, failed: [] },
        }],
      }),
    '/api/v1/activity': () => json({ error: { code: 'shutting_down', message: 'x' } }, 503),
  })
  renderDashboard()
  const libs = screen.getByRole('region', { name: 'Libraries' })
  expect(await within(libs).findByText('Films')).toBeInTheDocument()
  expect(within(libs).getByText('Last scan: never')).toBeInTheDocument()
  const jobs = screen.getByRole('region', { name: 'Jobs' })
  expect(within(jobs).getByText('scan · Films')).toBeInTheDocument()
  expect(within(jobs).getByText('3 added, 0 removed, 0 failed')).toBeInTheDocument()
  expect(await within(screen.getByRole('region', { name: 'Activity' })).findByRole('alert')).toHaveTextContent(
    'shutting_down (503)',
  )
})

test('empty jobs are not reported as nothing ever ran', async () => {
  stub({
    '/healthz': () => json({ status: 'ok' }),
    '/api/v1/libraries': () => json({ items: [] }),
    '/api/v1/jobs': () => json({ items: [] }),
    '/api/v1/activity': () => json({ items: [], dropped: 0 }),
  })
  renderDashboard()
  expect(await screen.findByText('No jobs since moss last started.')).toBeInTheDocument()
})

test('an unreachable moss shows an error in every panel', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('network') }))
  renderDashboard()
  expect(await screen.findAllByRole('alert')).toHaveLength(4)
})
