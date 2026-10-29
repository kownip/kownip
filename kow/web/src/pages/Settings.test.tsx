import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AppRoutes } from '../App'
import { ToastProvider } from '../hooks/useToast'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

const setting = (over: Record<string, unknown>) => ({
  type: 'integer', source: 'default', writable: true, restart_required: false, description: 'A setting.', ...over,
})
let items: Record<string, unknown>[]

beforeEach(() => {
  items = [
    setting({ key: 'MOSS_JOB_CONCURRENCY', value: 2, default: 2, minimum: 1, description: 'Jobs that run at once.' }),
    setting({ key: 'MOSS_LOG_LEVEL', type: 'enum', value: 'info', default: 'info', options: ['debug', 'info', 'warn', 'error'] }),
    setting({ key: 'MOSS_DATA_DIR', type: 'path', value: 'data', writable: false }),
    setting({ key: 'MOSS_TMDB_API_KEY', type: 'secret', set: true, writable: false }),
    setting({ key: 'MOSS_NEW_THING', type: 'string', value: 'x' }),
  ]
})

function mount(handler: (url: string, init?: RequestInit) => Response) {
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => handler(String(url), init)))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <MemoryRouter initialEntries={['/settings']}>
          <AppRoutes />
        </MemoryRouter>
      </ToastProvider>
    </QueryClientProvider>,
  )
}

test('shows one area at a time under tabs, with secrets and read-only rows', async () => {
  mount(() => json({ items }))
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toEqual(['Jobs', 'Logging', 'Server', 'Keys', 'Other'])
  expect(screen.getByRole('textbox', { name: 'Job concurrency' })).toBeTruthy()
  expect(screen.queryByText('Data folder')).toBeNull()
  fireEvent.click(screen.getByRole('tab', { name: 'Server' }))
  expect(screen.getByText('Data folder')).toBeTruthy()
  expect(screen.getByText('data')).toBeTruthy()
  expect(screen.queryByRole('textbox', { name: 'Data folder' })).toBeNull()
  fireEvent.click(screen.getByRole('tab', { name: 'Keys' }))
  expect(screen.getByText('Configured')).toBeTruthy()
  // a key KOW has no area for still shows, under Other, with a label made from its name
  fireEvent.click(screen.getByRole('tab', { name: 'Other' }))
  expect(screen.getByText('New thing')).toBeTruthy()
})

test('arrow keys move between tabs', async () => {
  mount(() => json({ items }))
  const first = await screen.findByRole('tab', { name: 'Jobs' })
  fireEvent.keyDown(first, { key: 'ArrowRight' })
  expect(screen.getByRole('tab', { name: 'Logging' }).getAttribute('aria-selected')).toBe('true')
})

test('a value below the minimum is refused before moss is asked', async () => {
  const fetcher = vi.fn(() => json({ items }))
  mount(fetcher)
  const input = await screen.findByRole('textbox', { name: 'Job concurrency' })
  fireEvent.change(input, { target: { value: '0' } })
  fireEvent.blur(input)
  expect(await screen.findByText('Must be at least 1.')).toBeTruthy()
  expect(fetcher).toHaveBeenCalledTimes(1)
})

test('a valid change is sent alone, then shown as saved with a reset', async () => {
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') {
      patched = JSON.parse(String(init.body))
      items[0] = { ...items[0], value: 4, source: 'stored' }
    }
    return json({ items })
  })
  const input = await screen.findByRole('textbox', { name: 'Job concurrency' })
  fireEvent.change(input, { target: { value: '4' } })
  fireEvent.blur(input)
  await waitFor(() => expect(patched).toEqual({ MOSS_JOB_CONCURRENCY: 4 }))
  expect(await screen.findByText('Saved')).toBeTruthy()
  expect(screen.getByText('Set in KOW')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Reset' }))
  await waitFor(() => expect(patched).toEqual({ MOSS_JOB_CONCURRENCY: null }))
})

test('an enum saves when a choice is picked', async () => {
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items })
  })
  fireEvent.click(await screen.findByRole('tab', { name: 'Logging' }))
  fireEvent.click(await screen.findByRole('radio', { name: 'debug' }))
  await waitFor(() => expect(patched).toEqual({ MOSS_LOG_LEVEL: 'debug' }))
})

test("moss's reason for refusing a value is shown on the row", async () => {
  mount((_url, init) =>
    init?.method === 'PATCH'
      ? json({ error: { code: 'invalid_value', message: 'no', details: { key: 'MOSS_JOB_CONCURRENCY', reason: 'too many for this disk' } } }, 400)
      : json({ items }),
  )
  const input = await screen.findByRole('textbox', { name: 'Job concurrency' })
  fireEvent.change(input, { target: { value: '9' } })
  fireEvent.blur(input)
  expect(await screen.findByText('too many for this disk')).toBeTruthy()
})

test('a loopback refusal explains where to change settings', async () => {
  mount((_url, init) =>
    init?.method === 'PATCH'
      ? json({ error: { code: 'loopback_only', message: 'no' } }, 403)
      : json({ items }),
  )
  const input = await screen.findByRole('textbox', { name: 'Job concurrency' })
  fireEvent.change(input, { target: { value: '3' } })
  fireEvent.blur(input)
  expect(await screen.findByText(/only accepts changes from the machine it runs on/)).toBeTruthy()
})

test('a failed load offers a retry', async () => {
  mount(() => json({ error: { code: 'x', message: 'x' } }, 500))
  expect(await screen.findByText("Couldn't load settings. Is moss running?")).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
})
