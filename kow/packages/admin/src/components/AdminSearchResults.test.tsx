import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AdminSearchResults, adminHitPath } from './AdminSearchResults'

let calls: ReturnType<typeof vi.fn>

beforeEach(() => {
  calls = vi.fn(async () =>
    new Response(JSON.stringify({
      items: [
        { kind: 'page', id: 'admin.pages.users', title: 'Users', subtitle: 'Page', matched: 'label', page: 'users' },
        { kind: 'setting', id: 'admin.settings.jobs.concurrency', title: 'Jobs at once', subtitle: 'Settings · Jobs', matched: 'label' },
        { kind: 'job', id: 'j1', title: 'Scan · Films', subtitle: 'Job · completed', matched: 'name' },
      ],
    }), { status: 200, headers: { 'Content-Type': 'application/json' } }),
  )
  vi.stubGlobal('fetch', calls)
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

test('admin hits map to portal routes', () => {
  const base = { title: 't', subtitle: '', matched: 'label' }
  expect(adminHitPath({ ...base, kind: 'page', id: 'admin.pages.users' })).toBe('/users')
  expect(adminHitPath({ ...base, kind: 'page', id: 'admin.pages.roles' })).toBe('/users')
  expect(adminHitPath({ ...base, kind: 'page', id: 'admin.pages.streams' })).toBe('/dashboard')
  expect(adminHitPath({ ...base, kind: 'setting', id: 'admin.settings.jobs.concurrency' })).toBe('/settings')
  expect(adminHitPath({ ...base, kind: 'job', id: 'j1' })).toBe('/jobs/j1')
  expect(adminHitPath({ ...base, kind: 'file', id: 'f' })).toBe('/libraries')
})

test('results are grouped by kind and link into the portal', async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/admin/dashboard']}>
        <AdminSearchResults query="us" onOpen={() => {}} />
      </MemoryRouter>
    </QueryClientProvider>,
  )
  expect(await screen.findByText('Users')).toBeTruthy()
  expect(screen.getByText('Pages')).toBeTruthy()
  expect(screen.getByText('Settings')).toBeTruthy()
  expect(screen.getByText('Scan · Films').closest('a')?.getAttribute('href')).toBe('/admin/jobs/j1')
  expect(String(calls.mock.calls.at(0)?.[0])).toContain('/api/v1/admin/search?q=us')
})

test('an empty query renders nothing and asks nothing', () => {
  const client = new QueryClient()
  const { container } = render(
    <QueryClientProvider client={client}>
      <MemoryRouter><AdminSearchResults query="  " onOpen={() => {}} /></MemoryRouter>
    </QueryClientProvider>,
  )
  expect(container.innerHTML).toBe('')
  expect(calls).not.toHaveBeenCalled()
})
