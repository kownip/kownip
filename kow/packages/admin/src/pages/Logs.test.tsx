import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

const calls: string[] = []

function fakeServer() {
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  return vi.fn(async (url: string) => {
    calls.push(url)
    const path = url.split('?')[0]
    if (path === '/api/v1/auth/me') return json(200, { id: 'u', username: 'root', display_name: 'Root', is_admin: true })
    if (path === '/api/v1/admin/logs/status')
      return json(200, {
        stored: true, file: true, used_bytes: 2048, max_bytes: 268435456,
        max_age_seconds: { low: 172800, normal: 1209600, high: 7776000 }, dropped: 0, purged: 0, last_purge: null,
        debug_until: '2099-01-01T00:00:00Z',
      })
    if (path === '/api/v1/admin/logs')
      return json(200, {
        items: [{ id: 2, time: '2026-11-20T10:00:00Z', level: 'error', priority: 'high', target: 'moss::server', message: 'api: internal error', fields: { error: 'boom' }, request_id: 'req-1' }],
        next_cursor: null,
      })
    if (path === '/api/v1/admin/logs/files') return json(200, { items: [{ name: 'moss.log', size: 4096, modified: '2026-11-20T10:00:00Z' }] })
    if (path === '/api/v1/admin/logs/files/moss.log') return new Response('line one\nline two\n', { status: 200 })
    return json(404, { error: { code: 'not_found', message: 'x' } })
  })
}

beforeEach(() => {
  calls.length = 0
  localStorage.clear()
  vi.stubGlobal('fetch', fakeServer())
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function renderAt(path: string) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath(path)]}>
          <PagesMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test('a request id in the address filters the log, and the status shows the debug window', async () => {
  renderAt('/logs?request_id=req-1')
  const table = await screen.findByRole('table', { name: 'Log rows' })
  expect(await within(table).findByText('api: internal error')).toBeInTheDocument()
  expect(within(table).getByText('error=boom')).toBeInTheDocument()
  expect(calls.some((url) => url.startsWith('/api/v1/admin/logs?') && url.includes('request_id=req-1'))).toBe(true)
  expect(await screen.findByText(/Debug logging is on until/)).toBeInTheDocument()
  expect(screen.getByText('2 KB of 256.0 MB')).toBeInTheDocument()
})

test('the Files tab lists the files and shows the end of one', async () => {
  renderAt('/logs?tab=files')
  expect(await screen.findByText('moss.log')).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'View' }))
  expect(await screen.findByText(/line two/)).toBeInTheDocument()
  // The side rail has a Download page too; the file's link is the one with a file address.
  expect(screen.getAllByRole('link', { name: 'Download' }).map((l) => l.getAttribute('href'))).toContain('/api/v1/admin/logs/files/moss.log?download=1')
})
