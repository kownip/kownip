import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { ToastProvider } from '@kow/shared'
import { cancelConfirm, confirmItsMe, withRecentSignInCheck } from '../testRecentSignIn'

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
    setting({ key: 'KOWNIP_JOBS_WORKERS', value: 2, default: 2, minimum: 0, description: 'Background tasks that run at once; zero selects automatically.' }),
    setting({ key: 'KOWNIP_SERVER_LOG_LEVEL', type: 'enum', value: 'info', default: 'info', options: ['debug', 'info', 'warn', 'error'] }),
    setting({ key: 'KOWNIP_SERVER_DATA_DIR', type: 'path', value: 'data', writable: false }),
    setting({ key: 'KOWNIP_METADATA_TMDB_API_KEY', type: 'secret', set: true, writable: false }),
    setting({ key: 'KOWNIP_METADATA_LANGUAGE', type: 'string', value: 'en-US', writable: false }),
    setting({ key: 'KOWNIP_METADATA_COUNTRY', type: 'string', value: 'US', writable: false }),
    setting({ key: 'KOWNIP_NEW_THING', type: 'string', value: 'x' }),
    setting({ key: 'KOWNIP_TRANSCODE_MAX_STREAMS', value: 2, default: 2, minimum: 1 }),
    setting({ key: 'KOWNIP_TRANSCODE_SEGMENT_DURATION_MS', value: 6000 }),
    setting({ key: 'KOWNIP_PLAYBACK_LINK_TTL', type: 'duration', value: '6h' }),
    setting({ key: 'KOWNIP_PLAYBACK_AUDIO_DEFAULT_LANGUAGE', type: 'string', value: 'none' }),
    setting({ key: 'KOWNIP_PLAYBACK_SUBTITLE_DEFAULT_LANGUAGE', type: 'string', value: 'none' }),
    setting({ key: 'KOWNIP_PLAYBACK_RESUME_MAX_PERCENT', value: 90 }),
    setting({ key: 'KOWNIP_LIBRARIES_DEFAULT_SCAN_SCHEDULE', type: 'string', value: 'manual', advanced: false }),
    setting({ key: 'KOWNIP_SEARCH_ONLINE_FOR_USERS', type: 'enum', value: 'false', options: ['false', 'true'], advanced: false }),
    setting({ key: 'KOWNIP_ACCOUNTS_COOKIE_SECURE', type: 'string', value: 'true', writable: false }),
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

test('shows one area at a time under tabs, with secrets and read-only rows', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }))
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toEqual(['General', 'Maintenance'])
  // the server's own settings are on General, which is the tab that opens
  expect(screen.getByText('Data Folder')).toBeTruthy()
  expect(screen.getByText('data')).toBeTruthy()
  expect(screen.queryByRole('textbox', { name: 'Data Folder' })).toBeNull()
  // a key KOW has no area for still shows, under Maintenance, with a label made from its name
  await openMaintenance()
  expect(screen.queryByText('Log Level')).toBeNull()
  expect(screen.getByText('New Thing')).toBeTruthy()
})

test('with Advanced off only basic rows and their tabs show', async () => {
  mount(() => json({ items }))
  const advancedSwitch = await screen.findByRole('switch', { name: 'Advanced' })
  // General is the only area left, so no tab bar is drawn
  expect(screen.queryByRole('tablist')).toBeNull()
  expect(advancedSwitch.getAttribute('aria-checked')).toBe('false')
  expect(screen.queryByRole('tab', { name: 'Playback' })).toBeNull()
})

test('the dotted key shows only while Advanced is on', async () => {
  mount(() => json({ items }), '/playback')
  await screen.findByRole('switch', { name: 'Advanced' })
  expect(screen.queryByText('admin.settings.transcode.max_streams')).toBeNull()
  expect(screen.queryByText('KOWNIP_TRANSCODE_MAX_STREAMS')).toBeNull()
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  expect(await screen.findByText('admin.settings.playback.link_ttl')).toBeTruthy()
})

test('turning Advanced on shows every tab and marks advanced rows', async () => {
  mount(() => json({ items }))
  await screen.findByRole('switch', { name: 'Advanced' })
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).not.toContain('Transcoding')
  expect(tabs.map((t) => t.textContent)).not.toContain('Server')
  expect(tabs.map((t) => t.textContent)).toContain('Maintenance')
  expect(localStorage.getItem('kow.settings.advanced')).toBe('1')
  cleanup()
  mount(() => json({ items }), '/playback')
  await screen.findByRole('switch', { name: 'Advanced' })
  const advancedRow = screen.getByText('Playback Link TTL').closest('li')
  expect(advancedRow?.getAttribute('data-tone')).toBe('advanced')
  expect(within(advancedRow as HTMLElement).getByText('Advanced')).toBeTruthy()
  const basicRow = screen.getByText('Transcode Max Streams').closest('li')
  expect(basicRow?.hasAttribute('data-tone')).toBe(false)
})

test("moss's advanced flag beats the KOW list", async () => {
  items = items.map((item) =>
    item.key === 'KOWNIP_TRANSCODE_MAX_STREAMS'
      ? { ...item, advanced: true }
      : item.key === 'KOWNIP_NEW_THING'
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
  await screen.findByRole('switch', { name: 'Advanced' })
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
  // General is all that is left: its rows show, the hidden area's do not, and no tab bar is drawn
  expect(await screen.findByText('Refresh interval')).toBeTruthy()
  expect(screen.queryByText('Data Folder')).toBeNull()
  await waitFor(() => expect(screen.queryByText('New Thing')).toBeNull())
  expect(screen.queryByRole('tablist')).toBeNull()
})

test('arrow keys move the focus between tabs; Enter or a click opens the focused one', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }))
  const first = await screen.findByRole('tab', { name: 'General' })
  first.focus()
  fireEvent.keyDown(first, { key: 'ArrowRight' })
  const maintenance = screen.getByRole('tab', { name: 'Maintenance' })
  expect(maintenance).toHaveFocus()
  expect(maintenance).toHaveAttribute('aria-selected', 'false')
  expect(first).toHaveAttribute('aria-selected', 'true')
  // Enter on a focused button is a click.
  fireEvent.click(maintenance)
  expect(maintenance).toHaveAttribute('aria-selected', 'true')
  expect(screen.getByRole('tabpanel')).toHaveAttribute('id', 'tabpanel-maintenance')
})

test('a legacy Tasks link opens Jobs settings even when all rows are advanced', async () => {
  mount(() => json({ items }), '/settings?area=tasks')
  expect(await screen.findByText('Turn on Advanced to see more settings.')).toBeTruthy()
  const nav = screen.getByRole('navigation', { name: 'Main' })
  const settingsLink = within(nav).getAllByRole('link', { name: 'Settings' })
    .find((link) => link.getAttribute('href') === adminPath('/jobs/settings'))
  expect(settingsLink).toHaveAttribute('aria-current', 'page')
  expect(screen.queryByRole('tab')).toBeNull()
  fireEvent.click(screen.getByRole('switch', { name: 'Advanced' }))
  expect(await screen.findByRole('textbox', { name: 'Background Workers' })).toBeTruthy()
})

test('a negative worker count is refused before moss is asked', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  const fetcher = vi.fn<(url: string, init?: RequestInit) => Response>(() => json({ items }))
  mount(fetcher, '/jobs/settings')
  const input = await screen.findByRole('textbox', { name: 'Background Workers' })
  fireEvent.change(input, { target: { value: '-1' } })
  fireEvent.blur(input)
  expect(await screen.findByText('Enter a whole number.')).toBeTruthy()
  // The side rail asks for the issue count too; only the settings calls count here.
  expect(fetcher.mock.calls.filter(([url]) => url.includes('/admin/config'))).toHaveLength(1)
})

test('a valid change is sent alone, then shown as saved with a reset', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') {
      patched = JSON.parse(String(init.body))
      items[0] = { ...items[0], value: 4, source: 'file' }
    }
    return json({ items })
  }, '/jobs/settings')
  const input = await screen.findByRole('textbox', { name: 'Background Workers' })
  fireEvent.change(input, { target: { value: '4' } })
  fireEvent.blur(input)
  await waitFor(() => expect(patched).toEqual({ KOWNIP_JOBS_WORKERS: 4 }))
  expect(await screen.findByText('Saved')).toBeTruthy()
  expect(screen.queryByText('Set in kownip')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Reset Background Workers' }))
  await waitFor(() => expect(patched).toEqual({ KOWNIP_JOBS_WORKERS: null }))
})

test('an enum saves when a choice is picked', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items })
  }, '/library/settings/metadata')
  fireEvent.click(await screen.findByRole('radio', { name: 'true' }))
  await waitFor(() => expect(patched).toEqual({ KOWNIP_SEARCH_ONLINE_FOR_USERS: 'true' }))
})

test('settings are grouped by purpose and log level stays on Developer', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }))
  expect(await screen.findByRole('heading', { name: 'Sign-in and setup' })).toBeTruthy()
  expect(screen.getByText('Cookie Secure')).toBeTruthy()
  await openMaintenance()
  expect(screen.queryByText('Log Level')).toBeNull()
  expect(screen.queryByText('Metadata Language')).toBeNull()
  expect(screen.queryByText('Metadata Country')).toBeNull()
  expect(screen.queryByText('Audio Default Language')).toBeNull()
  expect(screen.queryByText('Subtitle Default Language')).toBeNull()
  expect(screen.queryByText('Resume Max Percent')).toBeNull()
})

test('the Playback page groups audio, subtitles and resume rows', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }), '/playback')
  expect(await screen.findByRole('heading', { name: 'Audio and subtitles' })).toBeTruthy()
  expect(screen.getByText('Audio Default Language')).toBeTruthy()
  expect(screen.getByText('Subtitle Default Language')).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Resume and watched' })).toBeTruthy()
  expect(screen.getByText('Resume Max Percent')).toBeTruthy()
})

test("moss's reason for refusing a value is shown on the row", async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount((_url, init) =>
    init?.method === 'PATCH'
      ? json({ error: { code: 'invalid_value', message: 'no', details: { key: 'KOWNIP_JOBS_WORKERS', reason: 'too many for this disk' } } }, 400)
      : json({ items }),
    '/jobs/settings',
  )
  const input = await screen.findByRole('textbox', { name: 'Background Workers' })
  fireEvent.change(input, { target: { value: '9' } })
  fireEvent.blur(input)
  expect(await screen.findByText('too many for this disk')).toBeTruthy()
})

const proxies = (over: Record<string, unknown> = {}) => setting({
  key: 'KOWNIP_SERVER_TRUSTED_PROXIES', type: 'string', value: '127.0.0.0/8, ::1', default: '127.0.0.0/8, ::1', advanced: false, ...over,
})

test('trusted proxies have their own Proxy section, one address on each line', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  items.push(proxies())
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') {
      patched = JSON.parse(String(init.body))
      items[items.length - 1] = proxies({ value: '127.0.0.0/8, ::1, 10.0.3.100', source: 'file' })
    }
    return json({ items })
  })
  const section = (await screen.findByRole('heading', { name: 'Proxy' })).closest('section')!
  expect(within(section).getByText(/reads the visitor's real address from the X-Forwarded-For header/)).toBeTruthy()
  const field = within(section).getByRole('textbox', { name: 'Trusted Proxies' }) as HTMLTextAreaElement
  expect(field.value).toBe('127.0.0.0/8\n::1')
  fireEvent.change(field, { target: { value: '127.0.0.0/8\n::1\n10.0.3.100\n' } })
  fireEvent.blur(field)
  await waitFor(() => expect(patched).toEqual({ KOWNIP_SERVER_TRUSTED_PROXIES: '127.0.0.0/8, ::1, 10.0.3.100' }))
  await waitFor(() => expect(field.value).toBe('127.0.0.0/8\n::1\n10.0.3.100'))
  const server = screen.getByRole('heading', { name: 'Server' }).closest('section')!
  expect(within(server).queryByText('Trusted Proxies')).toBeNull()
})

test('the metrics token is a write-only secret in the Server section', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  const help = 'A Prometheus server on another computer sends this token to read /metrics. Leave empty to allow only admins and this computer.'
  items.push(setting({ key: 'KOWNIP_METRICS_TOKEN', type: 'secret', set: false, description: help }))
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items })
  })
  const server = (await screen.findByRole('heading', { name: 'Server' })).closest('section')!
  expect(within(server).getByText('Metrics Token')).toBeTruthy()
  expect(within(server).getByText(help)).toBeTruthy()
  expect(within(server).getByText('Not set')).toBeTruthy()
  fireEvent.click(within(server).getByRole('button', { name: 'Add token' }))
  const field = within(server).getByPlaceholderText('Paste your token') as HTMLInputElement
  expect(field.type).toBe('password')
  fireEvent.change(field, { target: { value: ' scrape-token ' } })
  fireEvent.click(within(server).getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(patched).toEqual({ KOWNIP_METRICS_TOKEN: 'scrape-token' }))
})

test('an unchanged proxy list is not sent', async () => {
  items.push(proxies())
  const fetches = vi.fn()
  mount((_url, init) => { if (init?.method === 'PATCH') fetches(); return json({ items }) })
  const field = await screen.findByRole('textbox', { name: 'Trusted Proxies' })
  fireEvent.change(field, { target: { value: '127.0.0.0/8, ::1' } })
  fireEvent.blur(field)
  expect((field as HTMLTextAreaElement).value).toBe('127.0.0.0/8\n::1')
  expect(fetches).not.toHaveBeenCalled()
})

test('the Proxy section names an address that sent a forwarding header but is not trusted', async () => {
  items.push(proxies())
  mount(() => json({ items, untrusted_proxy: '10.0.3.100' }))
  const section = (await screen.findByRole('heading', { name: 'Proxy' })).closest('section')!
  const notice = within(section).getByLabelText('Proxy notice')
  expect(notice.textContent).toBe('Requests with a forwarding header came from 10.0.3.100, which is not a trusted proxy. If this is your proxy, add it.')
})

test('there is no proxy notice when every forwarding header came from a trusted proxy', async () => {
  items.push(proxies())
  mount(() => json({ items }))
  const section = (await screen.findByRole('heading', { name: 'Proxy' })).closest('section')!
  expect(within(section).queryByLabelText('Proxy notice')).toBeNull()
})

test('a failed load offers a retry', async () => {
  mount(() => json({ error: { code: 'x', message: 'x' } }, 500))
  expect(await screen.findByText("Couldn't load the settings")).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Retry' })).toBeTruthy()
})

const hwItems = (): Record<string, unknown>[] => [
  setting({ key: 'KOWNIP_TRANSCODE_HWACCEL', type: 'enum', value: 'vaapi', default: 'none', options: ['none', 'smart', 'videotoolbox', 'qsv', 'vaapi'], advanced: false }),
  setting({ key: 'KOWNIP_TRANSCODE_HWACCEL_DEVICE', type: 'string', value: '', advanced: true }),
  setting({ key: 'KOWNIP_TRANSCODE_FFMPEG_PATH', type: 'string', value: '/usr/bin/ffmpeg', advanced: false }),
  // a real server always has playback settings; without a row the Playback area drops and no tab bar is drawn
  setting({ key: 'KOWNIP_PLAYBACK_LINK_TTL', type: 'duration', value: '6h', advanced: false }),
]
const hwMount = (hardware: unknown, rows = hwItems()) =>
  mount((url) => (url.includes('/transcode/hardware') ? json(hardware) : json({ items: rows })), '/playback')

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

test('a page with one area that has rows draws no tab bar', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  hwMount({ enabled: true, active: '', backends: [] }, hwItems().filter((r) => !String(r.key).startsWith('KOWNIP_PLAYBACK_')))
  expect(await screen.findByText('Hardware Encoder')).toBeTruthy()
  expect(screen.queryByRole('tablist')).toBeNull()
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
  }, '/playback')
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  const sw = await screen.findByRole('switch', { name: 'Off' })
  await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
  fireEvent.click(sw)
  // nvenc is faster but experimental, so the verified vaapi wins
  await waitFor(() => expect(patched).toEqual([{ KOWNIP_TRANSCODE_HWACCEL: 'vaapi' }]))
  expect(screen.queryByRole('button', { name: /restart/i })).toBeNull()
})

test('switching it off saves none', async () => {
  const patched: unknown[] = []
  mount((url, init) => {
    if (init?.method === 'PATCH') patched.push(JSON.parse(String(init.body)))
    return url.includes('/transcode/hardware') ? json(probe) : json({ items: hwItems() })
  }, '/playback')
  fireEvent.click(await screen.findByRole('tab', { name: 'Transcoding' }))
  fireEvent.click(await screen.findByRole('switch', { name: 'On' }))
  await waitFor(() => expect(patched).toEqual([{ KOWNIP_TRANSCODE_HWACCEL: 'none' }]))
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

test('Playback is its own page with its own tabs, and an old link to its tab follows', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }), '/settings?area=transcoding')
  expect((await screen.findAllByRole('tab')).map((t) => t.textContent)).toEqual(['Playback', 'Transcoding'])
  expect(screen.getByRole('tab', { name: 'Transcoding' }).getAttribute('aria-selected')).toBe('true')
})

const providerItems = (provider = 'tmdb', tmdb: Record<string, unknown> = {}) => [
  setting({ key: 'KOWNIP_METADATA_PROVIDER', type: 'enum', value: provider, default: 'tmdb', options: ['tmdb', 'tvdb', 'hybrid'], description: 'Which server supplies metadata.' }),
  setting({ key: 'KOWNIP_METADATA_TMDB_API_KEY', type: 'secret', set: true, source: 'default', description: 'Your TMDB key.', ...tmdb }),
  setting({ key: 'KOWNIP_METADATA_TVDB_API_KEY', type: 'secret', set: false, description: 'Your TVDB key.' }),
  setting({ key: 'KOWNIP_METADATA_LANGUAGE', type: 'string', value: 'en-US', advanced: false }),
]

test('the metadata server is picked from labelled choices, with each one explained behind a chevron', async () => {
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items: providerItems() })
  }, '/library/settings/metadata')
  await screen.findByRole('tab', { name: 'Metadata', selected: true })
  expect(screen.getByText('Metadata Server')).toBeTruthy()
  for (const name of ['TMDB', 'TVDB', 'Hybrid']) expect(screen.getByRole('radio', { name })).toBeTruthy()
  const toggle = screen.getByRole('button', { name: 'Show how each server works' })
  expect(toggle.getAttribute('aria-expanded')).toBe('false')
  fireEvent.click(toggle)
  expect(screen.getByRole('button', { name: 'Hide how each server works' }).getAttribute('aria-expanded')).toBe('true')
  const guide = screen.getByRole('list', { name: 'How each metadata server works' })
  expect(within(guide).getByText('In use')).toBeTruthy()
  expect(within(guide).getByText(/Movies from TMDB, series from TVDB/)).toBeTruthy()
  fireEvent.click(screen.getByRole('radio', { name: 'Hybrid' }))
  await waitFor(() => expect(patched).toEqual({ KOWNIP_METADATA_PROVIDER: 'hybrid' }))
})

test('only the key of the chosen metadata server is offered, and Hybrid offers both', async () => {
  const cases: [string, string[]][] = [['tmdb', ['TMDB API Key']], ['tvdb', ['TVDB API Key']], ['hybrid', ['TMDB API Key', 'TVDB API Key']]]
  for (const [provider, shown] of cases) {
    mount(() => json({ items: providerItems(provider) }), '/library/settings/metadata')
    await screen.findByRole('tab', { name: 'Metadata', selected: true })
    for (const name of ['TMDB API Key', 'TVDB API Key']) {
      expect(screen.queryByText(name) !== null, `${name} under ${provider}`).toBe(shown.includes(name))
    }
    cleanup()
  }
})

test('the TMDB key is the one that comes with moss, or your own', async () => {
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items: providerItems('tmdb') })
  }, '/library/settings/metadata')
  await screen.findByRole('tab', { name: 'Metadata', selected: true })
  expect(screen.getByText('Default')).toBeTruthy()
  expect((screen.getByRole('radio', { name: 'Use provided' }) as HTMLInputElement).checked).toBe(true)
  expect(screen.queryByPlaceholderText('Paste your key')).toBeNull()
  fireEvent.click(screen.getByRole('radio', { name: 'Bring your own' }))
  const field = screen.getByPlaceholderText('Paste your key') as HTMLInputElement
  expect(field.type).toBe('password')
  fireEvent.change(field, { target: { value: ' my-tmdb-key ' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(patched).toEqual({ KOWNIP_METADATA_TMDB_API_KEY: 'my-tmdb-key' }))
})

test('going back to the provided TMDB key from your own removes the stored one', async () => {
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items: providerItems('tmdb', { source: 'stored' }) })
  }, '/library/settings/metadata')
  await screen.findByRole('tab', { name: 'Metadata', selected: true })
  expect((screen.getByRole('radio', { name: 'Bring your own' }) as HTMLInputElement).checked).toBe(true)
  expect(screen.getByText('Configured')).toBeTruthy()
  fireEvent.click(screen.getByRole('radio', { name: 'Use provided' }))
  await waitFor(() => expect(patched).toEqual({ KOWNIP_METADATA_TMDB_API_KEY: null }))
})

test('backing out of Bring your own sends nothing', async () => {
  let sent = false
  mount((_url, init) => {
    if (init?.method === 'PATCH') sent = true
    return json({ items: providerItems('tmdb') })
  }, '/library/settings/metadata')
  await screen.findByRole('tab', { name: 'Metadata', selected: true })
  fireEvent.click(screen.getByRole('radio', { name: 'Bring your own' }))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(screen.queryByPlaceholderText('Paste your key')).toBeNull()
  expect((screen.getByRole('radio', { name: 'Use provided' }) as HTMLInputElement).checked).toBe(true)
  expect(sent).toBe(false)
})

test('a TVDB key is added in a password field and never shown again', async () => {
  let patched: unknown
  mount((_url, init) => {
    if (init?.method === 'PATCH') patched = JSON.parse(String(init.body))
    return json({ items: providerItems('tvdb') })
  }, '/library/settings/metadata')
  await screen.findByRole('tab', { name: 'Metadata', selected: true })
  expect(screen.getByText('Not set')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Add key' }))
  const field = screen.getByPlaceholderText('Paste your key') as HTMLInputElement
  expect(field.type).toBe('password')
  fireEvent.change(field, { target: { value: '  my-tvdb-key  ' } })
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  await waitFor(() => expect(patched).toEqual({ KOWNIP_METADATA_TVDB_API_KEY: 'my-tvdb-key' }))
  expect(screen.queryByPlaceholderText('Paste your key')).toBeNull()
  expect(screen.getByRole('link', { name: 'Get a TVDB key' }).getAttribute('href')).toBe('https://thetvdb.com/api-information')
})

test('a TVDB key already in the environment reads Default', async () => {
  mount(() => json({ items: providerItems('tvdb').map((s: Record<string, unknown>) => s.key === 'KOWNIP_METADATA_TVDB_API_KEY' ? { ...s, set: true, source: 'env' as const } : s) }), '/library/settings/metadata')
  await screen.findByRole('tab', { name: 'Metadata', selected: true })
  expect(screen.getByText('Default')).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Replace' })).toBeTruthy()
})

test('an empty key is refused before anything is sent', async () => {
  let sent = false
  mount((_url, init) => {
    if (init?.method === 'PATCH') sent = true
    return json({ items: providerItems('tvdb') })
  }, '/library/settings/metadata')
  await screen.findByRole('tab', { name: 'Metadata', selected: true })
  fireEvent.click(screen.getByRole('button', { name: 'Add key' }))
  fireEvent.click(screen.getByRole('button', { name: 'Save' }))
  expect(await screen.findByText('Paste the key first.')).toBeTruthy()
  expect(sent).toBe(false)
})

test('a link from search opens Jobs settings, turns Advanced on and points a Spotlight at the named row', async () => {
  Element.prototype.scrollIntoView = vi.fn()
  mount(() => json({ items }), '/settings?setting=admin.settings.jobs.workers')
  const spot = await screen.findByRole('dialog', { name: 'Setting: Background Workers' })
  expect(within(spot).getByText(/Background tasks that run at once/)).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Jobs' })).toBeTruthy()
  expect(screen.queryByRole('tab')).toBeNull()
  expect(document.querySelector('[data-setting="KOWNIP_JOBS_WORKERS"][data-spot-target]')).toBeTruthy()
  expect(spot.querySelector('.spot-ring')).toBeNull()
})

test('a link to a playback setting moves to the Playback page', async () => {
  Element.prototype.scrollIntoView = vi.fn()
  mount(() => json({ items }), '/settings?setting=admin.settings.playback.link_ttl')
  expect(await screen.findByRole('dialog', { name: /^Setting: / })).toBeTruthy()
  expect(document.querySelector('[data-setting="KOWNIP_PLAYBACK_LINK_TTL"]')).toBeTruthy()
})

test('the Library settings view has the General, Metadata and Naming tabs, under the Library title', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  mount(() => json({ items }), '/library/settings')
  const tabs = await screen.findAllByRole('tab')
  expect(tabs.map((t) => t.textContent)).toEqual(['General', 'Metadata', 'Naming'])
  expect(screen.getByRole('heading', { name: 'Library' })).toBeTruthy()
  // the title row's Settings button is pressed here, and is the way back
  expect(screen.getByRole('button', { name: 'Settings' }).getAttribute('aria-pressed')).toBe('true')
  expect(screen.getByText('Library Scan Schedule')).toBeTruthy()
  fireEvent.click(screen.getByRole('tab', { name: 'Metadata' }))
  expect(screen.getByRole('heading', { name: 'Search' })).toBeTruthy()
  expect(screen.getByText('Search Online for Users')).toBeTruthy()
  expect(screen.getByText('Metadata Language')).toBeTruthy()
  expect(screen.getByText('Metadata Country')).toBeTruthy()
  expect(screen.getByText('Default')).toBeTruthy()
  expect(screen.queryByText('Background Workers')).toBeNull()
})

test.each([['libraries', 'General', 'Library Scan Schedule'], ['metadata', 'Metadata', 'Metadata Language']])(
  'an old /settings?area=%s link lands on the Library settings %s tab',
  async (area, tab, row) => {
    localStorage.setItem('kow.settings.advanced', '1')
    mount(() => json({ items }), `/settings?area=${area}`)
    const selected = await screen.findByRole('tab', { name: tab })
    expect(selected.getAttribute('aria-selected')).toBe('true')
    expect(screen.getByText(row)).toBeTruthy()
    expect(screen.getByRole('heading', { name: 'Library' })).toBeTruthy()
  },
)

test('a link from search opens a Library settings tab and points at the named row', async () => {
  Element.prototype.scrollIntoView = vi.fn()
  mount(() => json({ items }), '/settings?area=metadata&setting=admin.settings.metadata.language')
  expect(await screen.findByRole('dialog', { name: 'Setting: Metadata Language' })).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Library' })).toBeTruthy()
  expect(screen.getByRole('tab', { name: 'Metadata', selected: true })).toBeTruthy()
  expect(screen.getByRole('switch', { name: 'Advanced' })).toHaveAttribute('aria-checked', 'true')
  expect(document.querySelector('[data-setting="KOWNIP_METADATA_LANGUAGE"][data-spot-target]')).toBeTruthy()
})

const stillsItems = () => [
  setting({ key: 'KOWNIP_METADATA_STILLS', type: 'enum', value: 'on', default: 'on', options: ['on', 'off'], advanced: true }),
  setting({ key: 'KOWNIP_METADATA_STILLS_MAX_SIZE', value: 0, default: 0, minimum: 0, advanced: true }),
  setting({ key: 'KOWNIP_METADATA_STILLS_MAX_AGE', type: 'duration', value: '0s', default: '0s', advanced: true }),
]
const usage = { kinds: [{ kind: 'poster', files: 10, bytes: 5_000_000 }, { kind: 'still', files: 3400, bytes: 1_288_490_189 }], total_bytes: 1_293_490_189 }
const stillsRoute = (answer: () => Response, saved: string[] = []) => (url: string, init?: RequestInit) => {
  if (url.includes('/admin/images/usage')) return answer()
  if (url.includes('/admin/config') && init?.method === 'PATCH') { saved.push(String(init.body)); return json({ items }) }
  return json({ items })
}

test('the stills settings show with the space the full-size stills use', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  items = [...items, ...stillsItems()]
  mount(stillsRoute(() => json(usage)), '/settings?area=metadata')
  expect(await screen.findByText('Full-size episode stills use 1.2 GB in 3,400 files.')).toBeTruthy()
  expect(screen.getByRole('heading', { name: 'Episode stills' })).toBeTruthy()
  expect(screen.getByText('Full-size Episode Stills')).toBeTruthy()
  expect(screen.getByText('Episode Still Size Limit (GB)')).toBeTruthy()
  expect(screen.getByText('Episode Still Age Limit')).toBeTruthy()
})

test('the stills usage line says when no still is stored and when sizes were not recorded', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  items = [...items, ...stillsItems()]
  mount(stillsRoute(() => json({ kinds: [{ kind: 'poster', files: 2, bytes: 10 }], total_bytes: 10 })), '/settings?area=metadata')
  expect(await screen.findByText('No full-size episode stills are stored.')).toBeTruthy()
  cleanup()
  mount(stillsRoute(() => json({ kinds: [{ kind: 'still', files: 1, bytes: 0 }], total_bytes: 0 })), '/settings?area=metadata')
  expect(await screen.findByText('1 file of full-size episode stills are stored. Their size was not recorded when they were saved.')).toBeTruthy()
})

test('a failed stills usage shows an error with a retry and the settings still save', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  items = [...items, ...stillsItems()]
  const saved: string[] = []
  let ok = false
  mount(stillsRoute(() => (ok ? json(usage) : json({ error: { code: 'internal', message: 'no' } }, 500)), saved), '/settings?area=metadata')
  expect(await screen.findByText("Couldn't read the space the stills use")).toBeTruthy()
  const size = await screen.findByRole('textbox', { name: 'Episode Still Size Limit (GB)' })
  fireEvent.change(size, { target: { value: '20' } })
  fireEvent.blur(size)
  await waitFor(() => expect(saved).toEqual(['{"KOWNIP_METADATA_STILLS_MAX_SIZE":20}']))
  ok = true
  fireEvent.click(screen.getByRole('button', { name: /retry/i }))
  expect(await screen.findByText('Full-size episode stills use 1.2 GB in 3,400 files.')).toBeTruthy()
})

test("trusted proxies after an old sign-in: Confirm it's you saves them; Cancel keeps the typed list and shows no error", async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  items.push(proxies())
  const patched: unknown[] = []
  mount((_url, init) => {
    if (init?.method === 'PATCH') {
      patched.push(JSON.parse(String(init.body)))
      items[items.length - 1] = proxies({ value: '127.0.0.0/8, ::1, 10.0.3.100', source: 'file' })
    }
    return json({ items })
  })
  const check = withRecentSignInCheck(globalThis.fetch as (url: string, init?: RequestInit) => Promise<Response>,
    (method, _path, body) => method === 'PATCH' && 'KOWNIP_SERVER_TRUSTED_PROXIES' in (body as object))
  vi.stubGlobal('fetch', check.fetch)
  const section = (await screen.findByRole('heading', { name: 'Proxy' })).closest('section')!
  const field = within(section).getByRole('textbox', { name: 'Trusted Proxies' }) as HTMLTextAreaElement
  fireEvent.change(field, { target: { value: '127.0.0.0/8\n::1\n10.0.3.100' } })
  fireEvent.blur(field)
  await cancelConfirm()
  expect(field.value).toBe('127.0.0.0/8\n::1\n10.0.3.100')
  expect(within(section).queryByRole('alert')).toBeNull()
  expect(patched).toEqual([])

  fireEvent.blur(field)
  await confirmItsMe()
  await waitFor(() => expect(patched).toEqual([{ KOWNIP_SERVER_TRUSTED_PROXIES: '127.0.0.0/8, ::1, 10.0.3.100' }]))
  expect(check.state.guardedCalls).toHaveLength(3)
})

test('a cache size is typed with a unit and saved to kownip in bytes', async () => {
  localStorage.setItem('kow.settings.advanced', '1')
  const row = setting({ key: 'KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES', value: 2147483648, default: 1073741824, minimum: 1, source: 'stored' })
  const bodies: unknown[] = []
  mount((_url, init) => {
    if (init?.method === 'PATCH') bodies.push(JSON.parse(String(init.body)))
    return json({ items: [row] })
  }, '/playback')
  const field = await screen.findByRole<HTMLInputElement>('textbox', { name: 'Media Cache Size' })
  expect(field.value).toBe('2G')
  expect(screen.getByText('Default 1G')).toBeTruthy()

  fireEvent.change(field, { target: { value: '512' } })
  fireEvent.blur(field)
  expect(await screen.findByText('Use a size such as 512M or 2G.')).toBeTruthy()
  expect(bodies).toEqual([])

  fireEvent.change(field, { target: { value: '512M' } })
  fireEvent.blur(field)
  await waitFor(() => expect(bodies).toHaveLength(1))
  expect(JSON.stringify(bodies[0])).toContain('"KOWNIP_PLAYBACK_MEDIA_CACHE_BYTES":536870912')
})
