import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { ToastProvider } from '@kow/shared'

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
  localStorage.clear()
  items = [
    setting({ key: 'MOSS_TASK_WORKERS', value: 2, default: 2, minimum: 0, description: 'Background tasks that run at once; zero selects automatically.' }),
    setting({ key: 'MOSS_LOG_LEVEL', type: 'enum', value: 'info', default: 'info', options: ['debug', 'info', 'warn', 'error'] }),
    setting({ key: 'MOSS_DATA_DIR', type: 'path', value: 'data', writable: false }),
    setting({ key: 'MOSS_TMDB_API_KEY', type: 'secret', set: true, writable: false }),
    setting({ key: 'MOSS_NEW_THING', type: 'string', value: 'x' }),
    setting({ key: 'MOSS_TRANSCODE_MAX_STREAMS', value: 2, default: 2, minimum: 1 }),
    setting({ key: 'MOSS_SEGMENT_SECONDS', value: 6 }),
    setting({ key: 'MOSS_PLAYBACK_TTL', type: 'duration', value: '6h' }),
  ]
})

function mount(handler: (url: string, init?: RequestInit) => Response, path = '/settings') {
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => handler(String(url), init)))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <MemoryRouter initialEntries={[adminPath(path)]}>
          <PagesMount />
        </MemoryRouter>
      </ToastProvider>
    </QueryClientProvider>,
  )
}

const openMaintenance = async () => fireEvent.click(await screen.findByRole('tab', { name: 'Maintenance' }))
const openTasks = async () => fireEvent.click(await screen.findByRole('tab', { name: 'Tasks' }))

test('shows one area at a time under tabs, with secrets and read-only rows', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }))
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toEqual(['General', 'Playback', 'Metadata', 'Tasks', 'Transcoding', 'Server', 'Maintenance'])
  fireEvent.click(screen.getByRole('tab', { name: 'Server' }))
  expect(screen.getByText('Data folder')).toBeTruthy()
  expect(screen.getByText('data')).toBeTruthy()
  expect(screen.queryByRole('textbox', { name: 'Data folder' })).toBeNull()
  fireEvent.click(screen.getByRole('tab', { name: 'Metadata' }))
  expect(screen.getByText('Configured')).toBeTruthy()
  await openTasks()
  expect(screen.getByText('Background workers')).toBeTruthy()
  // a key KOW has no area for still shows, under Maintenance, with a label made from its name
  await openMaintenance()
  expect(screen.getByText('Log level')).toBeTruthy()
  expect(screen.getByText('New thing')).toBeTruthy()
})

test('with Advanced off only basic rows and their tabs show', async () => {
  mount(() => json({ items }))
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toEqual(['General', 'Playback', 'Metadata'])
  expect(screen.getByRole('switch', { name: 'Advanced' }).getAttribute('aria-checked')).toBe('false')
  fireEvent.click(screen.getByRole('tab', { name: 'Playback' }))
  const panel = screen.getByRole('tabpanel')
  expect(within(panel).getByRole('textbox', { name: 'Transcode max streams' })).toBeTruthy()
  expect(within(panel).queryByText('Playback TTL')).toBeNull()
  expect(within(panel).queryByText('Advanced')).toBeNull()
})

test('turning Advanced on shows every tab and marks advanced rows', async () => {
  mount(() => json({ items }))
  await screen.findAllByRole('tab')
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toContain('Transcoding')
  expect(tabs.map((t) => t.textContent)).toContain('Server')
  expect(tabs.map((t) => t.textContent)).toContain('Maintenance')
  expect(localStorage.getItem('kow.settings.advanced')).toBe('1')
  fireEvent.click(screen.getByRole('tab', { name: 'Playback' }))
  const advancedRow = screen.getByText('Playback TTL').closest('li')
  expect(advancedRow?.hasAttribute('data-advanced')).toBe(true)
  expect(within(advancedRow as HTMLElement).getByText('Advanced')).toBeTruthy()
  const basicRow = screen.getByText('Transcode max streams').closest('li')
  expect(basicRow?.hasAttribute('data-advanced')).toBe(false)
})

test("moss's advanced flag beats the KOW list", async () => {
  items = items.map((item) =>
    item.key === 'MOSS_TRANSCODE_MAX_STREAMS'
      ? { ...item, advanced: true }
      : item.key === 'MOSS_LOG_LEVEL'
        ? { ...item, advanced: false }
        : item,
  )
  mount(() => json({ items }))
  const tabs = await screen.findAllByRole('tab')
  const labels = tabs.map((t) => t.textContent)
  expect(labels).toContain('Maintenance')
  expect(labels).not.toContain('Playback')
})

test('an unknown key is advanced and sits in Maintenance', async () => {
  mount(() => json({ items }))
  await screen.findAllByRole('tab')
  expect(screen.queryByText('New thing')).toBeNull()
  expect(screen.queryByRole('tab', { name: 'Maintenance' })).toBeNull()
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  await openMaintenance()
  expect(screen.getByText('New thing')).toBeTruthy()
})

test('the open tab falls back to the first visible tab when Advanced is turned off', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }), '/settings?area=server')
  expect(await screen.findByText('Data folder')).toBeTruthy()
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  await waitFor(() => expect(screen.getByRole('tab', { name: 'General' }).getAttribute('aria-selected')).toBe('true'))
})

test('arrow keys move between tabs', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }))
  const first = await screen.findByRole('tab', { name: 'General' })
  fireEvent.keyDown(first, { key: 'ArrowRight' })
  expect(screen.getByRole('tab', { name: 'Playback' }).getAttribute('aria-selected')).toBe('true')
})

test('a negative worker count is refused before moss is asked', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  const fetcher = vi.fn(() => json({ items }))
  mount(fetcher)
  await openTasks()
  const input = await screen.findByRole('textbox', { name: 'Background workers' })
  fireEvent.change(input, { target: { value: '-1' } })
  fireEvent.blur(input)
  expect(await screen.findByText('Enter a whole number.')).toBeTruthy()
  expect(fetcher).toHaveBeenCalledTimes(1)
})

test('a valid change is sent alone, then shown as saved with a reset', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') {
      patched = JSON.parse(String(init.body))
      items[0] = { ...items[0], value: 4, source: 'stored' }
    }
    return json({ items })
  })
  await openTasks()
  const input = await screen.findByRole('textbox', { name: 'Background workers' })
  fireEvent.change(input, { target: { value: '4' } })
  fireEvent.blur(input)
  await waitFor(() => expect(patched).toEqual({ MOSS_TASK_WORKERS: 4 }))
  expect(await screen.findByText('Saved')).toBeTruthy()
  expect(screen.getByText('Set in KOW')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Reset' }))
  await waitFor(() => expect(patched).toEqual({ MOSS_TASK_WORKERS: null }))
})

test('an enum saves when a choice is picked', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items })
  })
  await openMaintenance()
  fireEvent.click(await screen.findByRole('radio', { name: 'debug' }))
  await waitFor(() => expect(patched).toEqual({ MOSS_LOG_LEVEL: 'debug' }))
})

test("moss's reason for refusing a value is shown on the row", async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount((_url, init) =>
    init?.method === 'PATCH'
      ? json({ error: { code: 'invalid_value', message: 'no', details: { key: 'MOSS_TASK_WORKERS', reason: 'too many for this disk' } } }, 400)
      : json({ items }),
  )
  await openTasks()
  const input = await screen.findByRole('textbox', { name: 'Background workers' })
  fireEvent.change(input, { target: { value: '9' } })
  fireEvent.blur(input)
  expect(await screen.findByText('too many for this disk')).toBeTruthy()
})

test('a loopback refusal explains where to change settings', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount((_url, init) =>
    init?.method === 'PATCH'
      ? json({ error: { code: 'loopback_only', message: 'no' } }, 403)
      : json({ items }),
  )
  await openTasks()
  const input = await screen.findByRole('textbox', { name: 'Background workers' })
  fireEvent.change(input, { target: { value: '3' } })
  fireEvent.blur(input)
  expect(await screen.findByText(/only accepts changes from the machine it runs on/)).toBeTruthy()
})

test('a failed load offers a retry', async () => {
  mount(() => json({ error: { code: 'x', message: 'x' } }, 500))
  expect(await screen.findByText("Couldn't load settings. Is moss running?")).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
})
