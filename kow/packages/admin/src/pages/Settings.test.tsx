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
    setting({ key: 'MOSS_METADATA_LANGUAGE', type: 'string', value: 'en-US', writable: false }),
    setting({ key: 'MOSS_METADATA_COUNTRY', type: 'string', value: 'US', writable: false }),
    setting({ key: 'MOSS_NEW_THING', type: 'string', value: 'x' }),
    setting({ key: 'MOSS_TRANSCODE_MAX_STREAMS', value: 2, default: 2, minimum: 1 }),
    setting({ key: 'MOSS_SEGMENT_SECONDS', value: 6 }),
    setting({ key: 'MOSS_PLAYBACK_TTL', type: 'duration', value: '6h' }),
    setting({ key: 'MOSS_AUDIO_DEFAULT_LANGUAGE', type: 'string', value: 'none' }),
    setting({ key: 'MOSS_SUBTITLE_DEFAULT_LANGUAGE', type: 'string', value: 'none' }),
    setting({ key: 'MOSS_RESUME_MAX_PERCENT', value: 90 }),
    setting({ key: 'MOSS_LIBRARY_SCAN_INTERVAL', type: 'string', value: 'manual', advanced: false }),
    setting({ key: 'MOSS_SEARCH_ONLINE_FOR_USERS', type: 'enum', value: 'false', options: ['false', 'true'], advanced: false }),
    setting({ key: 'MOSS_COOKIE_SECURE', type: 'string', value: 'true', writable: false }),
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
  expect(tabs.map((t) => t.textContent)).toEqual(['General', 'Libraries', 'Playback', 'Metadata', 'Tasks', 'Transcoding', 'Maintenance'])
  // the server's own settings are on General, which is the tab that opens
  expect(screen.getByText('Data Folder')).toBeTruthy()
  expect(screen.getByText('data')).toBeTruthy()
  expect(screen.queryByRole('textbox', { name: 'Data Folder' })).toBeNull()
  fireEvent.click(screen.getByRole('tab', { name: 'Metadata' }))
  expect(screen.getByText('Configured')).toBeTruthy()
  await openTasks()
  expect(screen.getByText('Background Workers')).toBeTruthy()
  // a key KOW has no area for still shows, under Maintenance, with a label made from its name
  await openMaintenance()
  expect(screen.queryByText('Log Level')).toBeNull()
  expect(screen.getByText('New Thing')).toBeTruthy()
})

test('with Advanced off only basic rows and their tabs show', async () => {
  mount(() => json({ items }))
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toEqual(['General', 'Libraries', 'Playback', 'Metadata'])
  expect(screen.getByRole('switch', { name: 'Advanced' }).getAttribute('aria-checked')).toBe('false')
  fireEvent.click(screen.getByRole('tab', { name: 'Playback' }))
  const panel = screen.getByRole('tabpanel')
  expect(within(panel).getByRole('textbox', { name: 'Transcode Max Streams' })).toBeTruthy()
  expect(within(panel).queryByText('Playback TTL')).toBeNull()
  expect(within(panel).queryByText('Advanced')).toBeNull()
})

test('turning Advanced on shows every tab and marks advanced rows', async () => {
  mount(() => json({ items }))
  await screen.findAllByRole('tab')
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toContain('Transcoding')
  expect(tabs.map((t) => t.textContent)).not.toContain('Server')
  expect(tabs.map((t) => t.textContent)).toContain('Maintenance')
  expect(localStorage.getItem('kow.settings.advanced')).toBe('1')
  fireEvent.click(screen.getByRole('tab', { name: 'Playback' }))
  const advancedRow = screen.getByText('Playback TTL').closest('li')
  expect(advancedRow?.hasAttribute('data-advanced')).toBe(true)
  expect(within(advancedRow as HTMLElement).getByText('Advanced')).toBeTruthy()
  const basicRow = screen.getByText('Transcode Max Streams').closest('li')
  expect(basicRow?.hasAttribute('data-advanced')).toBe(false)
})

test("moss's advanced flag beats the KOW list", async () => {
  items = items.map((item) =>
    item.key === 'MOSS_TRANSCODE_MAX_STREAMS'
      ? { ...item, advanced: true }
      : item.key === 'MOSS_NEW_THING'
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
  expect(screen.queryByText('New Thing')).toBeNull()
  expect(screen.queryByRole('tab', { name: 'Maintenance' })).toBeNull()
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  await openMaintenance()
  expect(screen.getByText('New Thing')).toBeTruthy()
})

test('the open tab falls back to the first visible tab when Advanced is turned off', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }), '/settings?area=maintenance')
  expect(await screen.findByText('New Thing')).toBeTruthy()
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  await waitFor(() => expect(screen.getByRole('tab', { name: 'General' }).getAttribute('aria-selected')).toBe('true'))
})

test('arrow keys move between tabs', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }))
  const first = await screen.findByRole('tab', { name: 'General' })
  fireEvent.keyDown(first, { key: 'ArrowRight' })
  expect(screen.getByRole('tab', { name: 'Libraries' }).getAttribute('aria-selected')).toBe('true')
})

test('a negative worker count is refused before moss is asked', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  const fetcher = vi.fn(() => json({ items }))
  mount(fetcher)
  await openTasks()
  const input = await screen.findByRole('textbox', { name: 'Background Workers' })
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
  const input = await screen.findByRole('textbox', { name: 'Background Workers' })
  fireEvent.change(input, { target: { value: '4' } })
  fireEvent.blur(input)
  await waitFor(() => expect(patched).toEqual({ MOSS_TASK_WORKERS: 4 }))
  expect(await screen.findByText('Saved')).toBeTruthy()
  expect(screen.queryByText('Set in KOW')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Reset Background Workers' }))
  await waitFor(() => expect(patched).toEqual({ MOSS_TASK_WORKERS: null }))
})

test('an enum saves when a choice is picked', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items })
  })
  fireEvent.click(await screen.findByRole('tab', { name: 'Metadata' }))
  fireEvent.click(await screen.findByRole('radio', { name: 'true' }))
  await waitFor(() => expect(patched).toEqual({ MOSS_SEARCH_ONLINE_FOR_USERS: 'true' }))
})

test('settings are grouped by purpose and log level stays on Developer', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }))
  fireEvent.click(await screen.findByRole('tab', { name: 'Libraries' }))
  expect(screen.getByText('Library Scan Interval')).toBeTruthy()
  fireEvent.click(screen.getByRole('tab', { name: 'Playback' }))
  expect(screen.getByRole('heading', { name: 'Audio and subtitles' })).toBeTruthy()
  expect(screen.getByText('Audio Default Language')).toBeTruthy()
  expect(screen.getByText('Subtitle Default Language')).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Resume and watched' })).toBeTruthy()
  expect(screen.getByText('Resume Max Percent')).toBeTruthy()
  fireEvent.click(screen.getByRole('tab', { name: 'Metadata' }))
  expect(screen.getByRole('heading', { name: 'Search' })).toBeTruthy()
  expect(screen.getByText('Search Online for Users')).toBeTruthy()
  expect(screen.getByText('Metadata Language')).toBeTruthy()
  expect(screen.getByText('Metadata Country')).toBeTruthy()
  fireEvent.click(screen.getByRole('tab', { name: 'General' }))
  expect(screen.getByRole('heading', { name: 'Sign-in and setup' })).toBeTruthy()
  expect(screen.getByText('Cookie Secure')).toBeTruthy()
  await openMaintenance()
  expect(screen.queryByText('Log Level')).toBeNull()
  expect(screen.queryByText('Metadata Language')).toBeNull()
  expect(screen.queryByText('Metadata Country')).toBeNull()
  expect(screen.queryByText('Audio Default Language')).toBeNull()
  expect(screen.queryByText('Subtitle Default Language')).toBeNull()
  expect(screen.queryByText('Resume Max Percent')).toBeNull()
})

test("moss's reason for refusing a value is shown on the row", async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount((_url, init) =>
    init?.method === 'PATCH'
      ? json({ error: { code: 'invalid_value', message: 'no', details: { key: 'MOSS_TASK_WORKERS', reason: 'too many for this disk' } } }, 400)
      : json({ items }),
  )
  await openTasks()
  const input = await screen.findByRole('textbox', { name: 'Background Workers' })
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
  const input = await screen.findByRole('textbox', { name: 'Background Workers' })
  fireEvent.change(input, { target: { value: '3' } })
  fireEvent.blur(input)
  expect(await screen.findByText(/only accepts changes from the machine it runs on/)).toBeTruthy()
})

test('a failed load offers a retry', async () => {
  mount(() => json({ error: { code: 'x', message: 'x' } }, 500))
  expect(await screen.findByText("Couldn't load settings. Is moss running?")).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
})

const hwItems = (): Record<string, unknown>[] => [
  setting({ key: 'MOSS_HWACCEL', type: 'enum', value: 'vaapi', default: 'none', options: ['none', 'smart', 'videotoolbox', 'qsv', 'vaapi'], advanced: false }),
  setting({ key: 'MOSS_HWACCEL_DEVICE', type: 'string', value: '', advanced: true }),
  setting({ key: 'MOSS_FFMPEG_PATH', type: 'string', value: '/usr/bin/ffmpeg', advanced: false }),
]
const hwMount = (hardware: unknown, rows = hwItems()) =>
  mount((url) => (url.includes('/transcode/hardware') ? json(hardware) : json({ items: rows })))

test('hardware settings sit under Transcoding, not Maintenance', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  hwMount({ enabled: true, active: '', backends: [] })
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  expect(screen.getByText('Hardware Encoder')).toBeTruthy()
  expect(screen.getByText('Hardware Device')).toBeTruthy()
  expect(screen.queryByRole('tab', { name: 'Maintenance' })).toBeNull()
  // its own heading in the left column, beside the area's, once ordinary transcoding rows are shown
  expect(screen.getByRole('heading', { name: 'Hardware Acceleration' })).toBeTruthy()
})

test('the Transcoding tab lists what the probe found', async () => {
  hwMount({
    enabled: true,
    active: 'vaapi',
    backends: [
      { name: 'vaapi', usable: true, experimental: false, codecs: ['h264', 'hevc'], speed: 13.8, first_segment: 0.87 },
      { name: 'qsv', usable: false, reason: 'driver_error', detail: 'unsupported', experimental: false, codecs: [], speed: 0, first_segment: 0 },
    ],
  })
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  await screen.findByText('In use')
  const report = screen.getByLabelText('Encoders found')
  expect(within(report).getByText(/h264, hevc · 13.8× realtime/)).toBeTruthy()
  expect(within(report).getByText(/the driver refused the test encode/)).toBeTruthy()
  expect(within(report).getByText(/New streams encode with vaapi\./)).toBeTruthy()
})

test('the report says the probe is still running while it is empty', async () => {
  hwMount({ enabled: true, active: '', backends: [] })
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  expect(await screen.findByText(/Probing this machine/)).toBeTruthy()
})

const probe = {
  enabled: true,
  active: 'vaapi',
  backends: [
    { name: 'qsv', usable: false, reason: 'driver_error', experimental: false, codecs: [], speed: 0, first_segment: 0 },
    { name: 'vaapi', usable: true, experimental: false, codecs: ['h264'], speed: 13.8, first_segment: 0.9 },
    { name: 'nvenc', usable: true, experimental: true, codecs: ['h264'], speed: 40, first_segment: 0.5 },
    { name: 'software', usable: true, experimental: false, codecs: ['h264'], speed: 4.6, first_segment: 1 },
  ],
}

test('the hardware settings open with the switch and offer only what the probe found usable', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  hwMount(probe)
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  const sw = await screen.findByRole('switch', { name: 'On' })
  expect(sw.getAttribute('aria-checked')).toBe('true')
  await screen.findByText(/New streams encode with/)
  const choice = screen.getByRole('radiogroup', { name: 'Hardware Encoder' })
  expect(within(choice).getAllByRole('radio').map((r) => (r as HTMLInputElement).value)).toEqual(['vaapi', 'nvenc'])
})

test('with hardware acceleration off the settings are closed and cannot be reached', async () => {
  const rows = hwItems()
  rows[0] = { ...rows[0], value: 'none' }
  hwMount(probe, rows)
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  const sw = await screen.findByRole('switch', { name: 'Off' })
  expect(sw.getAttribute('aria-checked')).toBe('false')
  const closed = document.querySelector('.set-expand') as HTMLElement
  expect(closed.getAttribute('data-open')).toBe('false')
  expect(closed.hasAttribute('inert')).toBe(true)
})

test('switching it on saves the fastest verified backend at once, and off saves none', async () => {
  const rows = hwItems()
  rows[0] = { ...rows[0], value: 'none' }
  const patched: unknown[] = []
  mount((url, init) => {
    if (init?.method === 'PATCH') patched.push(JSON.parse(String(init.body)))
    return url.includes('/transcode/hardware') ? json(probe) : json({ items: rows })
  })
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  const sw = await screen.findByRole('switch', { name: 'Off' })
  await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(sw)
  // nvenc is faster but experimental, so the verified vaapi wins
  await waitFor(() => expect(patched).toEqual([{ MOSS_HWACCEL: 'vaapi' }]))
  expect(screen.queryByRole('button', { name: /restart/i })).toBeNull()
})

test('switching it off saves none', async () => {
  const patched: unknown[] = []
  mount((url, init) => {
    if (init?.method === 'PATCH') patched.push(JSON.parse(String(init.body)))
    return url.includes('/transcode/hardware') ? json(probe) : json({ items: hwItems() })
  })
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  fireEvent.click(await screen.findByRole('switch', { name: 'On' }))
  await waitFor(() => expect(patched).toEqual([{ MOSS_HWACCEL: 'none' }]))
})

test('switching it on is not possible when nothing is usable', async () => {
  const rows = hwItems()
  rows[0] = { ...rows[0], value: 'none' }
  hwMount({ enabled: true, active: '', backends: [probe.backends[0], probe.backends[3]] }, rows)
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  const sw = await screen.findByRole('switch', { name: 'Off' })
  expect(await screen.findByText(/No usable hardware was found/)).toBeTruthy()
  expect((sw as HTMLButtonElement).disabled).toBe(true)
})

const offRows = () => {
  const rows = hwItems()
  rows[0] = { ...rows[0], value: 'none' }
  return rows
}

test('a notice under the heading says hardware is worth turning on, and can be closed', async () => {
  hwMount(probe, offRows())
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  await screen.findByText(/New streams encode with/)
  expect(screen.queryByText('Worth turning on')).toBeNull() // not until the pointer is over the section
  fireEvent.mouseEnter(screen.getByRole('heading', { name: 'Hardware Acceleration' }))
  expect(await screen.findByText('Worth turning on')).toBeTruthy()
  expect(screen.getByText(/The best hardware encoder for this machine is vaapi, which runs at 13.8× realtime, against 4.6× realtime in software/)).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Dismiss suggestion' }))
  expect(screen.queryByText('Worth turning on')).toBeNull()
})

test('the notice says software is the better fit when the hardware is slower', async () => {
  hwMount({ enabled: true, active: 'vaapi', backends: [
    { name: 'vaapi', usable: true, experimental: false, codecs: ['h264'], speed: 2.5, first_segment: 0.9 },
    { name: 'software', usable: true, experimental: false, codecs: ['h264'], speed: 4.6, first_segment: 1 },
  ] })
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  await screen.findByText(/New streams encode with/)
  fireEvent.mouseEnter(screen.getByRole('heading', { name: 'Hardware Acceleration' }))
  expect(await screen.findByText('Software is the better fit')).toBeTruthy()
})

test('the notice points at a faster encoder when a slower one is chosen', async () => {
  const rows = hwItems()
  rows[0] = { ...rows[0], value: 'qsv' }
  hwMount({ enabled: true, active: 'qsv', backends: [
    { name: 'qsv', usable: true, experimental: false, codecs: ['h264'], speed: 5, first_segment: 0.9 },
    probe.backends[1],
    probe.backends[3],
  ] }, rows)
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  await screen.findByText(/New streams encode with/)
  fireEvent.mouseEnter(screen.getByRole('heading', { name: 'Hardware Acceleration' }))
  expect(await screen.findByText('A faster encoder is available')).toBeTruthy()
})

test('there is no notice when the choice is already a good one', async () => {
  hwMount(probe)
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  await screen.findByText(/New streams encode with vaapi/)
  fireEvent.mouseEnter(screen.getByRole('heading', { name: 'Hardware Acceleration' }))
  expect(screen.queryByRole('button', { name: 'Dismiss suggestion' })).toBeNull()
})

test('with one usable encoder the Hardware Encoder row is fixed, not a choice', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  hwMount({ enabled: true, active: 'vaapi', backends: [probe.backends[1], probe.backends[3]] })
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  await screen.findByText(/One hardware encoder is usable/)
  expect(screen.queryByRole('radiogroup', { name: 'Hardware Encoder' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Reset Hardware Encoder' })).toBeNull() // nothing to reset to
})
