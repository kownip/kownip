import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { acquisitionClient } from '../../testAcquisition'
import type { DownloaderSettings, UsenetServer, UsenetSnapshot } from '../api/queries/downloader'
import { generalOf, generalPart, generalProblems, streamingOf, streamingPart, streamingProblems } from './downloader/settings/settingsModel'
import { serverFormOf, serverInput, serverProblems, takesSource } from './downloader/settings/serverModel'
import { settingsPath } from './downloader/settings/settingsLink'

const T = '2026-01-01T00:00:00Z'

const client = (over: Record<string, unknown>) => ({
  id: 'c1', name: 'Newshosting', kind: 'usenet', protocol: 'usenet', host: 'news.example', port: 563, use_tls: true, url_base: '', username: 'me', secret_set: true,
  secret_problem: null, category: 'kownip', priority: 1, enabled: true, remove_completed: true, remove_failed: true, watch_folder: '', completed_folder: '',
  on_demand: false, seed_ratio: null, seed_minutes: null, connections: 40, on_import_failure: 'wait', redownload_failed: true, tags: ['anime'], idle_connections: 2,
  created_at: T, updated_at: T, ...over,
})

const liveServer = (over: Partial<UsenetServer>): UsenetServer => ({
  key: 'k1', client_ids: ['c1'], name: 'Newshosting', host: 'news.example', port: 563, tls: true, username: 'me', priority: 1, backup: false, state: 'connected',
  connections: { open: 20, busy: 12, connecting: 0, limit: 40 }, rate_bytes_per_second: 0, articles: { ok: 1, missing: 0, failed: 0 }, bytes: 0, error: null, error_at: null, ...over,
})

const usenet = (over: Partial<UsenetSnapshot> = {}): UsenetSnapshot => ({
  paused: false, resume_at: null, speed_limit_bytes_per_second: null, rate_bytes_per_second: 0, rate_history: [], remaining_bytes: 0, eta_seconds: null,
  working_folder: '/data/downloader', free_bytes: 200_000_000_000, activity: { streams: 0, downloads: 0 }, cache: { used_bytes: 0, capacity_bytes: 1, hits: 0, misses: 0 },
  servers: [liveServer({}), liveServer({ key: 'k2', client_ids: ['c3'], name: 'Newshosting EU', port: 443, state: 'error' })], jobs: [], warnings: [], ...over,
})

const FRESH: DownloaderSettings = {
  speed_limit_bytes_per_second: null, verify: 'header', repair: 'on', on_unhealthy: 'research',
  fast_start: { fast_start: true, fast_start_bytes: 20_000_000_000, fast_start_head_bytes: 33_554_432, fast_start_tail_bytes: 2_097_152, fast_start_max_age_days: 0 },
  prefetch: { prefetch_continue: true, prefetch_next_episode: true, prefetch_hover: true, prefetch_title_open: true, prefetch_connections: 2, prefetch_hover_dwell_ms: 500, prefetch_per_minute: 30 },
}

interface Opts {
  clients?: Record<string, unknown>[]
  snapshot?: { usenet: UsenetSnapshot | null; torrent: null }
  /** Settings the server holds at the start. */
  settings?: DownloaderSettings
  /** The refusal a settings PUT gets, as moss would send it. */
  refuse?: { field: string; message: string }
  /** What `GET .../dependents` answers. */
  dependents?: { files: number; episodes: number; movies: number; open_grabs: number }
  test?: Record<string, unknown>
}

/** The clients, the downloader snapshot and its settings, in memory. A PUT of the settings keeps what it was sent, and a
    refusal is a 400 with the field, as moss answers. */
function fakeServer(opts: Opts = {}) {
  const calls: { method: string; url: string; path: string; body: Record<string, unknown> }[] = []
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  let settings = opts.settings ?? FRESH
  let clients = opts.clients ?? [client({}), client({ id: 'c3', name: 'Newshosting EU', port: 443, priority: 2, tags: [] })]
  const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    calls.push({ method, url, path, body })
    if (path === '/api/v1/admin/download-clients' && method === 'GET') return json(200, { items: clients })
    if (path === '/api/v1/admin/download-clients' && method === 'POST') {
      const made = client({ id: 'new1', ...body })
      clients = [...clients, made]
      return json(201, made)
    }
    const one = path.match(/^\/api\/v1\/admin\/download-clients\/([^/]+)$/)
    if (one && method === 'PUT') {
      clients = clients.map((c) => (c.id === one[1] ? { ...c, ...body } : c))
      return json(200, clients.find((c) => c.id === one[1]))
    }
    if (one && method === 'DELETE') {
      clients = clients.filter((c) => c.id !== one[1])
      return new Response(null, { status: 204 })
    }
    if (path.endsWith('/dependents')) return json(200, opts.dependents ?? { files: 0, episodes: 0, movies: 0, open_grabs: 0 })
    if (path.endsWith('/fast-start')) {
      return json(200, { enabled: true, bytes_used: 1, bytes_limit: 20_000_000_000, entries: 0, full_entries: 0, ahead_entries: 0, hits_bytes: 0, miss_bytes: 0, skipped_bytes: 0, ceiling_bytes: 200_000_000_000, running: false })
    }
    if (path === '/api/v1/admin/download-client-tests') return json(200, opts.test ?? { ok: true, version: 'kownip 1', output_dirs: [] })
    if (path === '/api/v1/admin/downloader') return json(200, opts.snapshot ?? { usenet: usenet(), torrent: null })
    if (path === '/api/v1/admin/downloader/pause') return json(200, { paused: method === 'PUT', resume_at: null })
    if (path === '/api/v1/admin/downloader/settings') {
      if (method === 'GET') return json(200, settings)
      if (opts.refuse) return json(400, { error: { code: 'invalid_downloader_settings', message: opts.refuse.message, details: { field: opts.refuse.field } } })
      settings = body as DownloaderSettings
      return json(200, settings)
    }
    return json(404, { error: { code: 'not_found', message: `no route ${method} ${path}` } })
  })
  return {
    fetcher,
    calls,
    /** Changes the settings behind the page's back, as another admin would. */
    setSettings: (next: DownloaderSettings) => { settings = next },
    sent: (method: string, path: string) => calls.filter((c) => c.method === method && c.path === path),
  }
}

let fake: ReturnType<typeof fakeServer>
const use = (next: ReturnType<typeof fakeServer>) => { fake = next; vi.stubGlobal('fetch', next.fetcher) }
beforeEach(() => {
  localStorage.clear()
  use(fakeServer())
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const SETTINGS = '/api/v1/admin/downloader/settings'

/** Shows where the page is, so a test can see a route and the address of the settings. */
function Where() {
  const location = useLocation()
  return <output data-testid="where">{location.pathname}{location.search}</output>
}

function renderPage(path: string) {
  const queryClient = acquisitionClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={queryClient}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath(path)]}>
          <PagesMount />
          <Where />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

const where = () => screen.getByTestId('where').textContent
const openSettings = async (path: string) => {
  renderPage(path)
  return within(await screen.findByRole('dialog', { name: 'Downloader settings' }))
}
const tab = (dialog: ReturnType<typeof within>, name: string) => dialog.getByRole('tab', { name })
const speedBox = (dialog: ReturnType<typeof within>) => dialog.getByRole('spinbutton', { name: 'Speed limit' })

describe('opening it', () => {
  test('the Settings button at the end of the strip opens it on General, and the rail lists the sections', async () => {
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    fireEvent.click(within(strip).getByRole('button', { name: 'Settings' }))
    const dialog = within(await screen.findByRole('dialog', { name: 'Downloader settings' }))
    expect(where()).toContain('settings=general')
    const rail = within(dialog.getByRole('tablist', { name: 'Sections' }))
    expect(rail.getAllByRole('tab').map((t) => t.textContent?.replace(/\d+$/, ''))).toEqual(['General', 'Servers', 'Downloads', 'Streaming'])
    expect(tab(dialog, 'General')).toHaveAttribute('aria-selected', 'true')
    expect(await dialog.findByRole('form', { name: 'General settings' })).toBeTruthy()
  })

  test('the strip stands above the tabs of the page', async () => {
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    const tabs = screen.getByRole('tablist', { name: 'Downloader pages' })
    expect(strip.compareDocumentPosition(tabs) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(within(strip).getByRole('button', { name: 'Settings' })).toBeTruthy()
  })

  test.each([
    ['general', 'General settings'],
    ['servers', 'Servers'],
    ['downloads', 'Downloads settings'],
    ['streaming', 'Streaming settings'],
  ])('?settings=%s opens that section', async (section, shown) => {
    const dialog = await openSettings(`/download/downloader?settings=${section}`)
    expect(tab(dialog, section[0]!.toUpperCase() + section.slice(1))).toHaveAttribute('aria-selected', 'true')
    expect(dialog.getAllByRole(section === 'servers' ? 'list' : 'form', { name: shown }).length).toBeGreaterThan(0)
  })

  test('?settings=servers&server=<id> opens the form of that server, and its Servers link goes back to the list', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers&server=c3')
    expect(await dialog.findByRole('form', { name: 'Edit Newshosting EU' })).toBeTruthy()
    expect(dialog.getByLabelText('Port')).toHaveProperty('value', '443')
    fireEvent.click(dialog.getByRole('button', { name: 'Servers' }))
    expect(await dialog.findByRole('list', { name: 'Servers' })).toBeTruthy()
    expect(where()).not.toContain('server=')
  })

  test('it opens with no built-in client on, which is where the first server is added', async () => {
    use(fakeServer({ clients: [client({ kind: 'sabnzbd', name: 'SAB', host: 'sab.lan' })], snapshot: { usenet: null, torrent: null } }))
    renderPage('/download/downloader')
    fireEvent.click(await screen.findByRole('button', { name: 'Add a server' }))
    const dialog = within(await screen.findByRole('dialog', { name: 'Downloader settings' }))
    expect(where()).toContain('settings=servers')
    fireEvent.click(dialog.getByRole('button', { name: 'Add server' }))
    expect(await dialog.findByRole('form', { name: 'Add a server' })).toBeTruthy()
  })

  test('Torrent is in the rail only while there is a torrent client, or the address asks for it', async () => {
    cleanup()
    use(fakeServer({ clients: [client({}), client({ id: 'c2', name: 'Torrent Engine', kind: 'torrent', protocol: 'torrent', host: '', port: 0, seed_ratio: 2, seed_minutes: 90, connections: null, idle_connections: null })] }))
    const withTorrent = await openSettings('/download/downloader?settings=servers')
    expect(tab(withTorrent, 'Torrent')).toBeTruthy()
    cleanup()
    use(fakeServer())
    const without = await openSettings('/download/downloader?settings=servers')
    expect(without.queryByRole('tab', { name: 'Torrent' })).toBeNull()
    cleanup()
    use(fakeServer())
    const asked = await openSettings('/download/downloader?settings=torrent')
    expect(tab(asked, 'Torrent')).toHaveAttribute('aria-selected', 'true')
  })

  test('closing it takes the settings out of the address', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers&server=c1&part=queue')
    fireEvent.click(dialog.getByRole('button', { name: 'Close' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Downloader settings' })).toBeNull())
    expect(where()).not.toContain('settings=')
    expect(where()).not.toContain('server=')
    expect(where()).toContain('part=queue')
  })
})

describe('General', () => {
  test('saves the limit with the other settings as they are', async () => {
    const dialog = await openSettings('/download/downloader?settings=general')
    expect(dialog.getByRole('switch', { name: 'Limit the download speed' })).toHaveAttribute('aria-checked', 'false')
    expect(speedBox(dialog)).toHaveProperty('disabled', true)
    expect(dialog.queryByRole('button', { name: 'Save' })).toBeNull()
    fireEvent.click(dialog.getByRole('switch', { name: 'Limit the download speed' }))
    fireEvent.change(speedBox(dialog), { target: { value: '2.5' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', SETTINGS)).toHaveLength(1))
    expect(fake.sent('PUT', SETTINGS)[0]!.body).toEqual({ ...FRESH, speed_limit_bytes_per_second: 2_500_000 })
    // Saved: the buttons are Close again.
    await waitFor(() => expect(dialog.queryByRole('button', { name: 'Save' })).toBeNull())
    expect(await screen.findByText('Saved the settings.')).toBeTruthy()
  })

  test('turning the limit off sends none', async () => {
    use(fakeServer({ settings: { ...FRESH, speed_limit_bytes_per_second: 10_000_000 } }))
    const dialog = await openSettings('/download/downloader?settings=general')
    await waitFor(() => expect(speedBox(dialog)).toHaveProperty('value', '10'))
    fireEvent.click(dialog.getByRole('switch', { name: 'Limit the download speed' }))
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', SETTINGS)).toHaveLength(1))
    expect(fake.sent('PUT', SETTINGS)[0]!.body).toEqual({ ...FRESH, speed_limit_bytes_per_second: null })
  })

  test('a limit below 0.1 MB/s is refused in the form, and nothing is sent', async () => {
    const dialog = await openSettings('/download/downloader?settings=general')
    fireEvent.click(dialog.getByRole('switch', { name: 'Limit the download speed' }))
    fireEvent.change(speedBox(dialog), { target: { value: '0.05' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    expect(await dialog.findByText('Use 0.1 MB/s or more. For no limit, turn the limit off.')).toBeTruthy()
    expect(fake.sent('PUT', SETTINGS)).toHaveLength(0)
    fireEvent.change(speedBox(dialog), { target: { value: '0.1' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', SETTINGS)).toHaveLength(1))
    // 0.1 MB/s is under the API's 100 KiB/s: it goes as that.
    expect((fake.sent('PUT', SETTINGS)[0]!.body as DownloaderSettings).speed_limit_bytes_per_second).toBe(102_400)
  })

  test('the message of a 400 shows under its field', async () => {
    use(fakeServer({ refuse: { field: 'speed_limit_bytes_per_second', message: 'speed_limit_bytes_per_second is at least 102400; leave it out for no limit' } }))
    const dialog = await openSettings('/download/downloader?settings=general')
    fireEvent.click(dialog.getByRole('switch', { name: 'Limit the download speed' }))
    fireEvent.change(speedBox(dialog), { target: { value: '3' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    const field = speedBox(dialog)
    expect(await dialog.findByText(/is at least 102400/)).toBeTruthy()
    expect(field).toHaveAttribute('aria-invalid', 'true')
  })

  test('Cancel drops the edit', async () => {
    const dialog = await openSettings('/download/downloader?settings=general')
    fireEvent.click(dialog.getByRole('switch', { name: 'Limit the download speed' }))
    fireEvent.click(dialog.getByRole('button', { name: 'Cancel' }))
    expect(dialog.getByRole('switch', { name: 'Limit the download speed' })).toHaveAttribute('aria-checked', 'false')
    expect(dialog.queryByRole('button', { name: 'Save' })).toBeNull()
    expect(fake.sent('PUT', SETTINGS)).toHaveLength(0)
  })

  test('the pause shows its state and resumes at once', async () => {
    use(fakeServer({ snapshot: { usenet: usenet({ paused: true, resume_at: '2026-01-01T14:05:00Z' }), torrent: null } }))
    const dialog = await openSettings('/download/downloader?settings=general')
    expect(await dialog.findByText(/^Paused · resumes/)).toBeTruthy()
    fireEvent.click(dialog.getByRole('button', { name: 'Resume' }))
    await waitFor(() => expect(fake.sent('DELETE', '/api/v1/admin/downloader/pause')).toHaveLength(1))
  })
})

describe('Downloads', () => {
  test('saves the article check, the repair and what happens to a broken file, each explained in a line', async () => {
    const dialog = await openSettings('/download/downloader?settings=downloads')
    expect(dialog.getByText(/Checks every article of every playable file before it imports/)).toBeTruthy()
    fireEvent.click(dialog.getByRole('radio', { name: /^Full/ }))
    fireEvent.click(dialog.getByRole('switch', { name: /Repair with PAR2/ }))
    fireEvent.click(dialog.getByRole('radio', { name: /^Remove it/ }))
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', SETTINGS)).toHaveLength(1))
    expect(fake.sent('PUT', SETTINGS)[0]!.body).toEqual({ ...FRESH, verify: 'full', repair: 'off', on_unhealthy: 'remove' })
  })

  test('a section saves over what another admin changed since, not over its own old copy', async () => {
    const dialog = await openSettings('/download/downloader?settings=downloads')
    await dialog.findByRole('radio', { name: /^Full/ })
    fake.setSettings({ ...FRESH, speed_limit_bytes_per_second: 7_000_000 })
    fireEvent.click(dialog.getByRole('radio', { name: /^Full/ }))
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', SETTINGS)).toHaveLength(1))
    expect(fake.sent('PUT', SETTINGS)[0]!.body).toEqual({ ...FRESH, speed_limit_bytes_per_second: 7_000_000, verify: 'full' })
  })
})

describe('Streaming', () => {
  test('saves fast start and download ahead into their own objects', async () => {
    const dialog = await openSettings('/download/downloader?settings=streaming')
    fireEvent.click(dialog.getByRole('switch', { name: 'When the pointer rests on a title' }))
    fireEvent.change(dialog.getByLabelText('Connections for download ahead'), { target: { value: '4' } })
    fireEvent.change(dialog.getByLabelText('Remove files not played for'), { target: { value: '30' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', SETTINGS)).toHaveLength(1))
    expect(fake.sent('PUT', SETTINGS)[0]!.body).toEqual({
      ...FRESH,
      fast_start: { ...FRESH.fast_start, fast_start_max_age_days: 30 },
      prefetch: { ...FRESH.prefetch, prefetch_hover: false, prefetch_connections: 4 },
    })
  })

  test('a number out of its range is refused in the form', async () => {
    const dialog = await openSettings('/download/downloader?settings=streaming')
    fireEvent.change(dialog.getByLabelText('Connections for download ahead'), { target: { value: '9' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    expect(await dialog.findByText('Use a whole number from 1 to 8.')).toBeTruthy()
    expect(fake.sent('PUT', SETTINGS)).toHaveLength(0)
  })

  test('switching fast start off greys out the rest and keeps the values', async () => {
    const dialog = await openSettings('/download/downloader?settings=streaming')
    fireEvent.click(dialog.getByRole('switch', { name: 'Fast start' }))
    expect(dialog.getByLabelText('Remove files not played for')).toHaveProperty('disabled', true)
    expect(dialog.getByRole('switch', { name: 'Continue Watching' })).toHaveProperty('disabled', true)
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', SETTINGS)).toHaveLength(1))
    expect(fake.sent('PUT', SETTINGS)[0]!.body).toEqual({ ...FRESH, fast_start: { ...FRESH.fast_start, fast_start: false } })
  })
})

describe('Servers', () => {
  test('lists each server with its address, connections and state, and sums the connections of one account', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers')
    const list = await dialog.findByRole('list', { name: 'Servers' })
    const rows = within(list).getAllByRole('listitem').filter((li) => li.classList.contains('dlr-set-row'))
    expect(rows).toHaveLength(2)
    expect(rows[0]).toHaveTextContent('Newshosting')
    expect(rows[0]).toHaveTextContent('news.example:563 · TLS · 12 of 40 in use · Priority 1')
    expect(rows[0]).toHaveTextContent('Connected')
    expect(rows[1]).toHaveTextContent('news.example:443')
    expect(rows[1]).toHaveTextContent("Can't connect")
    expect(dialog.getByText('Newshosting: 80 connections across 2 servers')).toBeTruthy()
  })

  test('a server that is off says so, and is not in the sum', async () => {
    use(fakeServer({ clients: [client({}), client({ id: 'c3', name: 'Second', enabled: false })], snapshot: { usenet: usenet({ servers: [liveServer({})] }), torrent: null } }))
    const dialog = await openSettings('/download/downloader?settings=servers')
    const list = await dialog.findByRole('list', { name: 'Servers' })
    expect(within(list).getByText('Off')).toBeTruthy()
    expect(dialog.queryByText(/connections across/)).toBeNull()
  })

  test('Test sends the saved server and shows how it went', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers')
    fireEvent.click(await dialog.findByRole('button', { name: 'Test Newshosting' }))
    expect(await dialog.findByText('Connected. Version kownip 1.')).toBeTruthy()
    const sent = fake.sent('POST', '/api/v1/admin/download-client-tests')
    expect(sent).toHaveLength(1)
    expect(sent[0]!.body).toMatchObject({ id: 'c1', kind: 'usenet', host: 'news.example', connections: 40 })
    expect(sent[0]!.body).not.toHaveProperty('secret')
  })

  test('Test says why it failed', async () => {
    use(fakeServer({ test: { ok: false, error: { code: 'auth', message: 'The server refused the sign-in.' } } }))
    const dialog = await openSettings('/download/downloader?settings=servers')
    fireEvent.click(await dialog.findByRole('button', { name: 'Test Newshosting' }))
    expect(await dialog.findByText('The test failed: The server refused the sign-in.')).toBeTruthy()
  })

  test('Add server sends a new client with the connection fields and the routing group', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers')
    fireEvent.click(await dialog.findByRole('button', { name: 'Add server' }))
    const form = within(await dialog.findByRole('form', { name: 'Add a server' }))
    // The connection fields come first, then the routing.
    const titles = form.getAllByRole('group').map((g) => g.querySelector('legend')?.textContent)
    expect(titles).toEqual(['Connection', 'Routing'])
    fireEvent.change(form.getByLabelText('Name'), { target: { value: 'Eweka' } })
    fireEvent.change(form.getByLabelText('Host'), { target: { value: 'news.eweka.nl' } })
    fireEvent.change(form.getByLabelText('User name'), { target: { value: 'me' } })
    fireEvent.change(form.getByLabelText('Provider password'), { target: { value: 'secret' } })
    fireEvent.change(form.getByLabelText('Connections'), { target: { value: '20' } })
    fireEvent.change(form.getByLabelText('Priority'), { target: { value: '3' } })
    fireEvent.change(form.getByLabelText('Category'), { target: { value: 'tv' } })
    const tags = form.getByLabelText('Tags')
    fireEvent.change(tags, { target: { value: 'Anime' } })
    fireEvent.keyDown(tags, { key: 'Enter' })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('POST', '/api/v1/admin/download-clients')).toHaveLength(1))
    expect(fake.sent('POST', '/api/v1/admin/download-clients')[0]!.body).toMatchObject({
      name: 'Eweka', kind: 'usenet', host: 'news.eweka.nl', port: 563, use_tls: true, username: 'me', secret: 'secret', connections: 20, priority: 3,
      category: 'tv', tags: ['anime'], enabled: true, on_demand: false, remove_completed: true, remove_failed: true, on_import_failure: 'wait', redownload_failed: true,
    })
    // Saved: back to the list.
    expect(await dialog.findByRole('list', { name: 'Servers' })).toBeTruthy()
  })

  test('editing sends the whole client back: the tags stay, and an empty password keeps the stored one', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers&server=c1')
    const form = within(await dialog.findByRole('form', { name: 'Edit Newshosting' }))
    expect(form.getByRole('button', { name: 'Remove tag anime' })).toBeTruthy()
    fireEvent.change(form.getByLabelText('Connections'), { target: { value: '30' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', '/api/v1/admin/download-clients/c1')).toHaveLength(1))
    const body = fake.sent('PUT', '/api/v1/admin/download-clients/c1')[0]!.body
    expect(body).toMatchObject({ name: 'Newshosting', host: 'news.example', port: 563, connections: 30, idle_connections: 2, tags: ['anime'], on_demand: false })
    expect(body).not.toHaveProperty('secret')
    // A save that moves the server to the settings of this dialog never touches the downloader's own settings.
    expect(fake.sent('PUT', SETTINGS)).toHaveLength(0)
  })

  test('more kept-open connections than the connections is refused before it is sent', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers&server=c1')
    const form = within(await dialog.findByRole('form', { name: 'Edit Newshosting' }))
    fireEvent.change(form.getByLabelText('Connections'), { target: { value: '4' } })
    fireEvent.change(form.getByLabelText('Connections kept open'), { target: { value: '9' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    expect(await form.findByText('Use no more than the 4 connections.')).toBeTruthy()
    expect(fake.sent('PUT', '/api/v1/admin/download-clients/c1')).toHaveLength(0)
  })

  test('a refusal of a field shows under it', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers&server=c1')
    const form = within(await dialog.findByRole('form', { name: 'Edit Newshosting' }))
    const original = fake.fetcher.getMockImplementation()!
    fake.fetcher.mockImplementation(async (url: string, init?: RequestInit) => (
      init?.method === 'PUT' && url.endsWith('/c1')
        ? new Response(JSON.stringify({ error: { code: 'invalid_client', message: 'host: use a name or an address', details: { field: 'host' } } }), { status: 400 })
        : original(url, init)
    ))
    fireEvent.change(form.getByLabelText('Host'), { target: { value: 'bad host' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    expect(await form.findByText('host: use a name or an address')).toBeTruthy()
    expect(form.getByLabelText('Host')).toHaveAttribute('aria-invalid', 'true')
  })

  test('Test in the form tests what is typed, with the saved password when none is typed', async () => {
    const dialog = await openSettings('/download/downloader?settings=servers&server=c1')
    const form = within(await dialog.findByRole('form', { name: 'Edit Newshosting' }))
    fireEvent.change(form.getByLabelText('Host'), { target: { value: 'other.example' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Test' }))
    expect(await dialog.findByText('Connected. Version kownip 1.')).toBeTruthy()
    expect(fake.sent('POST', '/api/v1/admin/download-client-tests')[0]!.body).toMatchObject({ id: 'c1', host: 'other.example' })
  })

  test('Delete checks what streams from the server, asks, and deletes', async () => {
    use(fakeServer({ dependents: { files: 0, episodes: 0, movies: 0, open_grabs: 1 } }))
    const dialog = await openSettings('/download/downloader?settings=servers&server=c1')
    await dialog.findByRole('form', { name: 'Edit Newshosting' })
    fireEvent.click(dialog.getByRole('button', { name: 'Delete' }))
    const ask = within(await screen.findByRole('alertdialog', { name: 'Delete Newshosting?' }))
    expect(ask.getByText('1 download in this client is not finished. It stays in the queue with no client.')).toBeTruthy()
    fireEvent.click(ask.getByRole('button', { name: 'Delete' }))
    await waitFor(() => expect(fake.sent('DELETE', '/api/v1/admin/download-clients/c1')).toHaveLength(1))
    expect(fake.sent('DELETE', '/api/v1/admin/download-clients/c1')[0]!.url).toContain('dependents=keep')
    expect(await dialog.findByRole('list', { name: 'Servers' })).toBeTruthy()
  })

  test('a save that moves the server to another provider asks what streams from it first', async () => {
    use(fakeServer({ dependents: { files: 2, episodes: 1, movies: 0, open_grabs: 0 } }))
    const dialog = await openSettings('/download/downloader?settings=servers&server=c1')
    const form = within(await dialog.findByRole('form', { name: 'Edit Newshosting' }))
    fireEvent.change(form.getByLabelText('Host'), { target: { value: 'other.example' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    const ask = within(await screen.findByRole('alertdialog', { name: 'Save Newshosting?' }))
    expect(await ask.findByText('1 episode streams from this client.')).toBeTruthy()
    expect(fake.sent('PUT', '/api/v1/admin/download-clients/c1')).toHaveLength(0)
    fireEvent.click(ask.getByRole('button', { name: 'Keep' }))
    await waitFor(() => expect(fake.sent('PUT', '/api/v1/admin/download-clients/c1')).toHaveLength(1))
    expect(fake.sent('PUT', '/api/v1/admin/download-clients/c1')[0]!.url).toContain('dependents=keep')
  })
})

describe('Torrent', () => {
  const torrent = client({ id: 'c2', name: 'Torrent Engine', kind: 'torrent', protocol: 'torrent', host: '', port: 0, seed_ratio: 2, seed_minutes: 90, connections: null, idle_connections: null, tags: [] })

  test('edits the seed ratio, the seed minutes and on demand of the client', async () => {
    use(fakeServer({ clients: [client({}), torrent] }))
    const dialog = await openSettings('/download/downloader?settings=torrent')
    const form = within(await dialog.findByRole('form', { name: 'Torrent settings' }))
    expect(form.getByLabelText('Stop seeding at ratio')).toHaveProperty('value', '2')
    fireEvent.change(form.getByLabelText('Stop seeding at ratio'), { target: { value: '1.5' } })
    fireEvent.change(form.getByLabelText('Stop seeding after minutes'), { target: { value: '' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', '/api/v1/admin/download-clients/c2')).toHaveLength(1))
    const body = fake.sent('PUT', '/api/v1/admin/download-clients/c2')[0]!.body
    expect(body).toMatchObject({ name: 'Torrent Engine', kind: 'torrent', seed_ratio: 1.5, on_demand: false })
    expect(body).not.toHaveProperty('seed_minutes')
  })

  test('on demand turns the seed fields off and sends none', async () => {
    use(fakeServer({ clients: [client({}), torrent] }))
    const dialog = await openSettings('/download/downloader?settings=torrent')
    const form = within(await dialog.findByRole('form', { name: 'Torrent settings' }))
    fireEvent.click(form.getByRole('switch', { name: /On demand/ }))
    expect(form.getByLabelText('Stop seeding at ratio')).toHaveProperty('disabled', true)
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('PUT', '/api/v1/admin/download-clients/c2')).toHaveLength(1))
    const body = fake.sent('PUT', '/api/v1/admin/download-clients/c2')[0]!.body
    expect(body).toMatchObject({ on_demand: true })
    expect(body).not.toHaveProperty('seed_ratio')
  })

  test('with no torrent client, saving adds it', async () => {
    const dialog = await openSettings('/download/downloader?settings=torrent')
    const form = within(await dialog.findByRole('form', { name: 'Torrent settings' }))
    expect(form.getByText('kownip has no torrent client yet. Save to add it.')).toBeTruthy()
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    await waitFor(() => expect(fake.sent('POST', '/api/v1/admin/download-clients')).toHaveLength(1))
    expect(fake.sent('POST', '/api/v1/admin/download-clients')[0]!.body).toMatchObject({ name: 'Torrent Engine', kind: 'torrent', on_demand: false })
  })

  test('a ratio out of range is refused in the form', async () => {
    use(fakeServer({ clients: [client({}), torrent] }))
    const dialog = await openSettings('/download/downloader?settings=torrent')
    const form = within(await dialog.findByRole('form', { name: 'Torrent settings' }))
    fireEvent.change(form.getByLabelText('Stop seeding at ratio'), { target: { value: '5000' } })
    fireEvent.click(dialog.getByRole('button', { name: 'Save' }))
    expect(await form.findByText('Use 0 to 1000, or leave it empty.')).toBeTruthy()
    expect(fake.sent('PUT', '/api/v1/admin/download-clients/c2')).toHaveLength(0)
  })
})

describe('changes that are not saved', () => {
  test('closing asks first while a section holds changes, and Discard closes', async () => {
    const dialog = await openSettings('/download/downloader?settings=general')
    fireEvent.click(dialog.getByRole('switch', { name: 'Limit the download speed' }))
    fireEvent.click(dialog.getByRole('button', { name: 'Close' }))
    const ask = within(await screen.findByRole('alertdialog', { name: 'Discard your changes?' }))
    fireEvent.click(ask.getByRole('button', { name: 'Cancel' }))
    expect(screen.getByRole('dialog', { name: 'Downloader settings' })).toBeTruthy()
    fireEvent.click(dialog.getByRole('button', { name: 'Close' }))
    fireEvent.click(within(await screen.findByRole('alertdialog', { name: 'Discard your changes?' })).getByRole('button', { name: 'Discard' }))
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Downloader settings' })).toBeNull())
    expect(fake.sent('PUT', SETTINGS)).toHaveLength(0)
  })

  test('what was typed in a section stays while another shows', async () => {
    const dialog = await openSettings('/download/downloader?settings=general')
    fireEvent.click(dialog.getByRole('switch', { name: 'Limit the download speed' }))
    fireEvent.click(tab(dialog, 'Downloads'))
    expect(dialog.getByRole('radio', { name: /^Header/ })).toBeTruthy()
    fireEvent.click(tab(dialog, 'General'))
    expect(dialog.getByRole('switch', { name: 'Limit the download speed' })).toHaveAttribute('aria-checked', 'true')
    expect(dialog.getByRole('button', { name: 'Save' })).toBeTruthy()
  })
})

describe('the forms, without the page', () => {
  test('general: the limit in MB/s as bytes, and the least it takes', () => {
    expect(generalOf({ ...FRESH, speed_limit_bytes_per_second: 2_500_000 })).toEqual({ limited: true, mb: '2.5' })
    expect(generalOf({ ...FRESH, speed_limit_bytes_per_second: 102_400 }).mb).toBe('0.1')
    expect(generalPart({ limited: true, mb: '1,5' })).toEqual({ speed_limit_bytes_per_second: 1_500_000 })
    expect(generalPart({ limited: false, mb: '4' })).toEqual({ speed_limit_bytes_per_second: null })
    expect(generalProblems({ limited: true, mb: '' }).mb).toBe('Type a speed in MB/s.')
    expect(generalProblems({ limited: true, mb: '0.09' }).mb).toContain('0.1 MB/s or more')
    expect(generalProblems({ limited: false, mb: '0' })).toEqual({})
  })

  test('streaming: the form round-trips the settings and refuses numbers out of range', () => {
    expect(streamingPart(streamingOf(FRESH))).toEqual({ fast_start: FRESH.fast_start, prefetch: FRESH.prefetch })
    expect(streamingProblems(streamingOf(FRESH))).toEqual({})
    expect(Object.keys(streamingProblems({ ...streamingOf(FRESH), fast_start_max_age_days: '366', prefetch_per_minute: '0', prefetch_hover_dwell_ms: '1.5', prefetch_connections: '' }))).toEqual([
      'fast_start_max_age_days', 'prefetch_connections', 'prefetch_hover_dwell_ms', 'prefetch_per_minute',
    ])
  })

  test('server: a new one starts on TLS port 563, and only a change of provider takes the source', () => {
    const fresh = serverFormOf()
    expect(fresh).toMatchObject({ port: '563', tls: true, category: 'kownip', priority: '1', enabled: true, tags: [] })
    expect(serverInput({ ...fresh, name: ' ', host: ' h ' })).toMatchObject({ name: 'Usenet server', kind: 'usenet', host: 'h', secret: '' })
    const saved = client({}) as never
    const form = serverFormOf(saved)
    expect(takesSource(form, saved)).toBe(false)
    expect(takesSource({ ...form, connections: '12', tags: [] }, saved)).toBe(false)
    expect(takesSource({ ...form, host: 'other' }, saved)).toBe(true)
    expect(takesSource({ ...form, username: 'you' }, saved)).toBe(true)
    expect(takesSource({ ...form, port: '119' }, saved)).toBe(true)
    expect(serverProblems({ ...form, connections: '4', idle: '5' }).idle).toBe('Use no more than the 4 connections.')
    // With no connections typed, the default of 8 is the limit.
    expect(serverProblems({ ...form, connections: '', idle: '9' }).idle).toBe('Use no more than the 8 connections.')
  })

  test('settingsPath names the section, the server and on demand', () => {
    expect(settingsPath('torrent')).toBe('/download/downloader?settings=torrent')
    expect(settingsPath('servers', { server: 'c1' })).toBe('/download/downloader?settings=servers&server=c1')
    expect(settingsPath('servers', { server: 'new', demand: true })).toBe('/download/downloader?settings=servers&server=new&demand=1')
  })
})
