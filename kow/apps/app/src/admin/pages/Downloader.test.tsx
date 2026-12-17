import { afterEach, beforeEach, describe, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider } from '@kow/shared'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'
import { acquisitionClient } from '../../testAcquisition'
import { Sparkline } from '../components/Sparkline'
import { MIN_SPEED_LIMIT, hasBuiltinClient, type DownloaderSnapshot, type TorrentJob, type UsenetJob, type UsenetServer, type UsenetSnapshot } from '../api/queries/downloader'
import { jobPercent, jobWord, leftText, lowOnSpace, orderedJobs, pausedText, rate, sharedAccounts, isIdle } from './downloader/downloaderModel'

const T = '2026-01-01T00:00:00Z'

const client = (over: Record<string, unknown>) => ({
  id: 'c1', name: 'Usenet', kind: 'usenet', protocol: 'usenet', host: '', port: 563, use_tls: true, url_base: '', username: '', secret_set: true, secret_problem: null,
  category: 'kownip', priority: 1, enabled: true, remove_completed: true, remove_failed: true, watch_folder: '', completed_folder: '', on_demand: false,
  seed_ratio: null, seed_minutes: null, connections: null, verify: null, on_unhealthy: null, repair: null, created_at: T, updated_at: T, ...over,
})

const job = (over: Partial<UsenetJob>): UsenetJob => ({
  id: 'j1', client_id: 'c1', grab_id: 'g1', name: 'Some.Show.S01E01', category: 'kownip', state: 'downloading', step: null, step_percent: null,
  total_bytes: 2_000_000_000, remaining_bytes: 500_000_000, rate_bytes_per_second: 12_400_000, eta_seconds: 90, articles: { done: 1200, missing: 0 },
  message: null, added_at: T, finished_at: null, ...over,
})

const server = (over: Partial<UsenetServer>): UsenetServer => ({
  key: 'k1', client_ids: ['c1'], name: 'Newshosting', host: 'news.example', port: 563, tls: true, username: 'me', priority: 0, backup: false, state: 'connected',
  connections: { open: 20, busy: 12, connecting: 0, limit: 25 }, rate_bytes_per_second: 12_400_000, articles: { ok: 1_204_311, missing: 0, failed: 0 }, bytes: 4_000_000_000,
  error: null, error_at: null, ...over,
})

const usenet = (over: Partial<UsenetSnapshot> = {}): UsenetSnapshot => ({
  paused: false, resume_at: null, speed_limit_bytes_per_second: null, rate_bytes_per_second: 12_400_000, rate_history: [0, 5e6, 9e6, 12e6], remaining_bytes: 4_600_000_000,
  eta_seconds: 720, working_folder: '/data/downloader', free_bytes: 200_000_000_000, activity: { streams: 0, downloads: 1 },
  cache: { used_bytes: 0, capacity_bytes: 1_000_000_000, hits: 0, misses: 0 }, servers: [server({})], jobs: [job({}), job({ id: 'j2', name: 'Other.Show', state: 'completed', remaining_bytes: 0, rate_bytes_per_second: null, eta_seconds: null, finished_at: T })],
  warnings: [], ...over,
})

const torrentJob = (over: Partial<TorrentJob> = {}): TorrentJob => ({
  id: 'abc123', client_id: 'c2', grab_id: null, name: 'Linux.ISO', state: 'downloading', progress_percent: 40, total_bytes: 1_000_000_000, done_bytes: 400_000_000,
  rate_bytes_per_second: 2_000_000, upload_bytes_per_second: 100_000, peers: 7, ratio: 0.5, eta_seconds: 300, message: null, ...over,
})

const SETTINGS = { speed_limit_bytes_per_second: null as number | null, verify: 'header', repair: 'on', on_unhealthy: 'research', fast_start: { keep: 1 }, prefetch: { ahead: 2 } }

/** moss's clients list, the downloader snapshot, its pause and its settings, in memory. */
function fakeServer(opts: { clients?: unknown[]; snapshot?: DownloaderSnapshot; snapshotStatus?: number } = {}) {
  const calls: { method: string; path: string; body: unknown }[] = []
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  let snapshot: DownloaderSnapshot = opts.snapshot ?? { usenet: usenet(), torrent: null }
  let status = opts.snapshotStatus ?? 200
  const fetcher = vi.fn(async (url: string, init?: RequestInit) => {
    const path = url.split('?')[0]!
    const method = init?.method ?? 'GET'
    calls.push({ method, path, body: init?.body ? JSON.parse(String(init.body)) : undefined })
    if (path === '/api/v1/admin/download-clients') return json(200, { items: opts.clients ?? [client({})] })
    if (path === '/api/v1/admin/downloader') return status === 200 ? json(200, snapshot) : json(status, { error: { code: 'x', message: 'no' } })
    if (path === '/api/v1/admin/downloader/pause') return json(200, { paused: method === 'PUT', resume_at: null })
    if (path === '/api/v1/admin/downloader/settings') return json(200, method === 'PUT' ? JSON.parse(String(init!.body)) : SETTINGS)
    return json(404, { error: { code: 'not_found', message: `no route ${method} ${path}` } })
  })
  return { fetcher, calls, set: (next: DownloaderSnapshot) => { snapshot = next; status = 200 }, sent: (method: string, path: string) => calls.filter((c) => c.method === method && c.path === path) }
}

let fake: ReturnType<typeof fakeServer>
const use = (next: ReturnType<typeof fakeServer>) => { fake = next; vi.stubGlobal('fetch', next.fetcher) }
const scrolled = vi.fn()
beforeEach(() => {
  localStorage.clear()
  scrolled.mockClear()
  Element.prototype.scrollIntoView = function (this: Element) { scrolled(this.getAttribute('data-row')) }
  use(fakeServer())
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

function renderPage(path: string) {
  const queryClient = acquisitionClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={queryClient}>
      <AuthProvider>
        <MemoryRouter initialEntries={[adminPath(path)]}>
          <PagesMount />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

describe('the page and its place in the menus', () => {
  test('with no built-in client the page says so and links to Clients, and asks the engines nothing', async () => {
    use(fakeServer({ clients: [client({ kind: 'sabnzbd', name: 'SAB', host: 'sab.lan' })] }))
    renderPage('/download/downloader')
    expect(await screen.findByText(/No built-in download client is on/)).toBeTruthy()
    expect(screen.getByRole('link', { name: 'Go to Clients' })).toBeTruthy()
    expect(fake.sent('GET', '/api/v1/admin/downloader')).toHaveLength(0)
  })

  test('a disabled built-in client does not count', async () => {
    use(fakeServer({ clients: [client({ enabled: false })] }))
    renderPage('/download/downloader')
    expect(await screen.findByText(/No built-in download client is on/)).toBeTruthy()
    expect(hasBuiltinClient([client({ enabled: false }), client({ kind: 'sabnzbd' })] as never)).toBe(false)
    expect(hasBuiltinClient([client({}) as never])).toBe(true)
  })

  test('the Download page lists a Downloader tab only while a built-in client is on', async () => {
    use(fakeServer({ clients: [client({ kind: 'sabnzbd' })] }))
    renderPage('/download/history')
    await screen.findByRole('tab', { name: 'Clients' })
    expect(screen.queryByRole('tab', { name: 'Downloader' })).toBeNull()
    cleanup()
    use(fakeServer())
    renderPage('/download/history')
    expect(await screen.findByRole('tab', { name: 'Downloader' })).toBeTruthy()
  })
})

describe('the status strip', () => {
  test('running: the speed, what is left and the free space', async () => {
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    expect(strip).toHaveAttribute('data-state', 'running')
    expect(strip).toHaveTextContent('12.4 MB/s')
    expect(strip).toHaveTextContent('4.6 GB · 12 min')
    expect(strip).toHaveTextContent('200 GB free')
    expect(within(strip).getByRole('img', { name: /Download speed over the last 5 minutes, now 12.4 MB\/s/ })).toBeTruthy()
    expect(within(strip).getByRole('button', { name: 'Pause' })).toBeTruthy()
  })

  test('paused: says so, with the time it resumes, and offers Resume', async () => {
    use(fakeServer({ snapshot: { usenet: usenet({ paused: true, resume_at: '2026-01-01T14:05:00Z' }), torrent: null } }))
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    expect(strip).toHaveAttribute('data-state', 'paused')
    expect(strip).toHaveTextContent(/Paused · resumes/)
    fireEvent.click(within(strip).getByRole('button', { name: 'Resume' }))
    await waitFor(() => expect(fake.sent('DELETE', '/api/v1/admin/downloader/pause')).toHaveLength(1))
  })

  test('idle: nothing moves and nothing is left', async () => {
    use(fakeServer({ snapshot: { usenet: usenet({ rate_bytes_per_second: 0, remaining_bytes: 0, eta_seconds: null, jobs: [job({ state: 'completed' })] }), torrent: null } }))
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    expect(strip).toHaveAttribute('data-state', 'idle')
    expect(strip).toHaveTextContent('Idle')
    expect(strip).toHaveTextContent('Nothing left')
  })

  test('low free space is marked with a warning and says why', async () => {
    use(fakeServer({ snapshot: { usenet: usenet({ free_bytes: 1_000_000_000 }), torrent: null } }))
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    const free = within(strip).getByText('1.0 GB free')
    expect(free.closest('.dlr-stat')).toHaveAttribute('data-tone', 'warning')
    expect(free).toHaveAttribute('title', 'The downloads need 4.6 GB and the folder has 1.0 GB free.')
  })

  test('Pause pauses until someone resumes; a pause for a while sends its minutes', async () => {
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    fireEvent.click(within(strip).getByRole('button', { name: 'Pause' }))
    await waitFor(() => expect(fake.sent('PUT', '/api/v1/admin/downloader/pause')).toHaveLength(1))
    expect(fake.sent('PUT', '/api/v1/admin/downloader/pause')[0]!.body).toEqual({ minutes: null })
    fireEvent.click(within(strip).getByRole('button', { name: 'Pause for…' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: '15 min' }))
    await waitFor(() => expect(fake.sent('PUT', '/api/v1/admin/downloader/pause')).toHaveLength(2))
    expect(fake.sent('PUT', '/api/v1/admin/downloader/pause')[1]!.body).toEqual({ minutes: 15 })
  })

  test('the speed limit goes back with the other settings as they were read', async () => {
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    fireEvent.click(within(strip).getByRole('button', { name: /Speed limit/ }))
    fireEvent.click(await screen.findByRole('menuitemradio', { name: '10 MB/s' }))
    await waitFor(() => expect(fake.sent('PUT', '/api/v1/admin/downloader/settings')).toHaveLength(1))
    expect(fake.sent('PUT', '/api/v1/admin/downloader/settings')[0]!.body).toEqual({ ...SETTINGS, speed_limit_bytes_per_second: 10_000_000 })
  })

  test('a custom limit below the smallest the server takes is refused in the dialog', async () => {
    renderPage('/download/downloader')
    const strip = await screen.findByRole('region', { name: 'Downloader status' })
    fireEvent.click(within(strip).getByRole('button', { name: /Speed limit/ }))
    fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Custom…' }))
    const dialog = await screen.findByRole('dialog', { name: 'Set a speed limit' })
    fireEvent.change(within(dialog).getByRole('spinbutton'), { target: { value: '0.01' } })
    fireEvent.click(within(dialog).getByRole('button', { name: 'Set limit' }))
    expect(await within(dialog).findByText(/or more\. For no limit/)).toBeTruthy()
    expect(fake.sent('PUT', '/api/v1/admin/downloader/settings')).toHaveLength(0)
    fireEvent.change(within(dialog).getByRole('spinbutton'), { target: { value: '2.5' } })
    fireEvent.click(within(dialog).getByRole('button', { name: 'Set limit' }))
    await waitFor(() => expect(fake.sent('PUT', '/api/v1/admin/downloader/settings')).toHaveLength(1))
    expect((fake.sent('PUT', '/api/v1/admin/downloader/settings')[0]!.body as { speed_limit_bytes_per_second: number }).speed_limit_bytes_per_second).toBe(2_500_000)
  })
})

describe('the queue', () => {
  test('lists the open jobs before the finished ones and opens a row to its detail', async () => {
    renderPage('/download/downloader')
    const table = await screen.findByRole('table', { name: 'Downloads' })
    const rows = within(table).getAllByRole('row').slice(1)
    expect(rows[0]).toHaveTextContent('Some.Show.S01E01')
    expect(rows[0]).toHaveTextContent('75%')
    expect(rows[0]).toHaveTextContent('2 min')
    expect(rows[1]).toHaveTextContent('Other.Show')
    expect(rows[0]).toHaveAttribute('aria-expanded', 'false')
    fireEvent.click(within(table).getByText('Some.Show.S01E01'))
    expect(rows[0]).toHaveAttribute('aria-expanded', 'true')
    expect(table).toHaveTextContent('Show in Download')
    fireEvent.click(within(table).getByText('Some.Show.S01E01'))
    expect(rows[0]).toHaveAttribute('aria-expanded', 'false')
  })

  test('a ?job= link opens its row and lights it once', async () => {
    renderPage('/download/downloader?job=j2')
    const table = await screen.findByRole('table', { name: 'Downloads' })
    const row = await waitFor(() => {
      const found = table.querySelector('tr[data-row="j2"]')
      expect(found).toHaveClass('dlr-lit')
      return found!
    })
    expect(row).toHaveAttribute('aria-expanded', 'true')
    expect(table.querySelector('tr[data-row="j1"]')).toHaveAttribute('aria-expanded', 'false')
    expect(scrolled).toHaveBeenCalledExactlyOnceWith('j2')
  })

  test('a ?job= link to a job that is gone says so', async () => {
    renderPage('/download/downloader?job=nope')
    expect(await screen.findByText(/That download is not in the list any more/)).toBeTruthy()
  })

  test('with no jobs it says nothing is downloading', async () => {
    use(fakeServer({ snapshot: { usenet: usenet({ jobs: [], remaining_bytes: 0, rate_bytes_per_second: 0 }), torrent: null } }))
    renderPage('/download/downloader')
    expect(await screen.findByText(/Nothing is downloading/)).toBeTruthy()
  })
})

describe('connections and warnings', () => {
  test('a server card shows its connections, and a failing one says why and tries again', async () => {
    use(fakeServer({ snapshot: { usenet: usenet({ servers: [server({}), server({ key: 'k2', name: 'Backup', host: 'b.example', state: 'error', error: 'Sign-in refused', error_at: T, connections: { open: 0, busy: 0, connecting: 0, limit: 10 } })] }), torrent: null } }))
    renderPage('/download/downloader?engine=usenet&part=connections')
    const list = await screen.findByRole('list', { name: 'Usenet servers' })
    const cards = within(list).getAllByRole('listitem')
    expect(cards[0]).toHaveTextContent('Newshosting')
    expect(cards[0]).toHaveTextContent('12 of 25 in use')
    expect(cards[0]).toHaveTextContent('news.example:563')
    expect(within(cards[0]!).getByRole('meter')).toHaveAttribute('aria-valuenow', '12')
    expect(cards[1]).toHaveTextContent("Can't connect")
    expect(within(cards[1]!).getByRole('alert')).toHaveTextContent('Sign-in refused')
    const before = fake.sent('GET', '/api/v1/admin/downloader').length
    fireEvent.click(within(cards[1]!).getByRole('button', { name: 'Try again' }))
    await waitFor(() => expect(fake.sent('GET', '/api/v1/admin/downloader').length).toBeGreaterThan(before))
  })

  test('servers that share one account get a line that sums their connections', async () => {
    use(fakeServer({ snapshot: { usenet: usenet({ servers: [server({}), server({ key: 'k2', name: 'Newshosting', port: 119, connections: { open: 0, busy: 0, connecting: 0, limit: 10 } })] }), torrent: null } }))
    renderPage('/download/downloader?part=connections')
    const shared = await screen.findByRole('list', { name: 'Connections shared by one account' })
    expect(shared).toHaveTextContent('Newshosting: 35 connections across 2 servers')
  })

  test('the Warnings tab carries a count, and lists the warnings newest first', async () => {
    const warnings = [
      { at: '2026-01-01T00:02:00Z', level: 'error' as const, server: 'Newshosting', job: 'j1', text: 'Too many connections', repeats: 3 },
      { at: '2026-01-01T00:01:00Z', level: 'warning' as const, server: null, job: null, text: 'Slow server', repeats: 1 },
    ]
    use(fakeServer({ snapshot: { usenet: usenet({ warnings }), torrent: null } }))
    renderPage('/download/downloader?part=warnings')
    const tab = await screen.findByRole('tab', { name: /Warnings/ })
    expect(tab).toHaveTextContent('Warnings2')
    const list = await screen.findByRole('list', { name: 'Warnings' })
    const rows = within(list).getAllByRole('listitem')
    expect(rows[0]).toHaveTextContent('Too many connections')
    expect(rows[0]).toHaveTextContent('Newshosting · Some.Show.S01E01')
    expect(rows[0]).toHaveTextContent('×3')
    expect(rows[1]).toHaveTextContent('Slow server')
  })

  test('with no warnings the tab has no count and the page says so', async () => {
    renderPage('/download/downloader?part=warnings')
    expect(await screen.findByText(/No warnings\./)).toBeTruthy()
    expect(screen.getByRole('tab', { name: 'Warnings' }).querySelector('.kow-tab-count')).toBeNull()
  })
})

describe('the engines', () => {
  test('one engine on: no engine tabs, only the Usenet pages', async () => {
    renderPage('/download/downloader')
    await screen.findByRole('table', { name: 'Downloads' })
    expect(screen.queryByRole('tab', { name: 'Torrent' })).toBeNull()
    expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(expect.arrayContaining(['Queue', 'Connections', 'Warnings', 'Status']))
  })

  test('both engines on: a Usenet tab and a Torrent tab; the torrent list shows its rows', async () => {
    use(fakeServer({ clients: [client({}), client({ id: 'c2', kind: 'torrent', protocol: 'torrent' })], snapshot: { usenet: usenet(), torrent: { rate_bytes_per_second: 2_000_000, upload_bytes_per_second: 100_000, torrents: [torrentJob()] } } }))
    renderPage('/download/downloader')
    await screen.findByRole('table', { name: 'Downloads' })
    fireEvent.click(screen.getByRole('tab', { name: 'Torrent' }))
    const table = await screen.findByRole('table', { name: 'Torrents' })
    expect(table).toHaveTextContent('Linux.ISO')
    expect(table).toHaveTextContent('40%')
    expect(table).toHaveTextContent('0.50')
  })

  test('a ?job= link to a torrent opens the Torrent tab', async () => {
    use(fakeServer({ clients: [client({}), client({ id: 'c2', kind: 'torrent', protocol: 'torrent' })], snapshot: { usenet: usenet(), torrent: { rate_bytes_per_second: 0, upload_bytes_per_second: 0, torrents: [torrentJob()] } } }))
    renderPage('/download/downloader?job=abc123')
    expect(await screen.findByRole('table', { name: 'Torrents' })).toBeTruthy()
    await waitFor(() => expect(scrolled).toHaveBeenCalledWith('abc123'))
  })

  test('the last numbers stay when the server stops answering, and a first failure offers a retry', async () => {
    use(fakeServer({ snapshotStatus: 500 }))
    renderPage('/download/downloader')
    expect(await screen.findByText("Couldn't load the downloader")).toBeTruthy()
    expect(screen.getByRole('button', { name: /Try again|Retry/ })).toBeTruthy()
  })
})

describe('the Download queue', () => {
  test('a download of a built-in client links to its place in the Downloader; others do not', async () => {
    const entry = { id: 'q1', client_id: 'c1', client_name: 'Usenet', client_item_id: 'nzo/1', protocol: 'usenet', indexer_id: 'i1', release_title: 'Built.In.Release', guid: 'q1',
      info_hash: null, size: 1_000_000_000, quality: 'webdl-1080p', quality_name: 'WEBDL-1080p', custom_formats: [], languages: [], target: null, state: 'downloading', message: null,
      created_at: T, updated_at: T, can_pause: false, live: { status: 'downloading', total_bytes: 2_000_000_000, remaining_bytes: 500_000_000, eta_seconds: 60, message: null, seeding: false }, client_error: null }
    const base = fakeServer()
    const inner = base.fetcher.getMockImplementation()!
    base.fetcher.mockImplementation(async (url: string, init?: RequestInit) => {
      if (url.split('?')[0] === '/api/v1/admin/download-queue') return new Response(JSON.stringify({ items: [entry, { ...entry, id: 'q2', client_id: 'c9', release_title: 'Other.Release', client_item_id: 'x' }] }), { status: 200 })
      return inner(url, init)
    })
    use(base)
    renderPage('/download')
    const table = await screen.findByRole('table', { name: 'Queue' })
    const link = await within(table).findByRole('link', { name: 'Details of Built.In.Release in Downloader' })
    expect(link.getAttribute('href')).toContain('/download/downloader?job=nzo%2F1')
    expect(within(table).queryByRole('link', { name: 'Details of Other.Release in Downloader' })).toBeNull()
  })
})

describe('the words', () => {
  test('rate, left, paused text and idle', () => {
    expect(rate(10_000_000)).toBe('10 MB/s')
    expect(leftText({ remaining_bytes: 0, eta_seconds: null })).toBeNull()
    expect(leftText({ remaining_bytes: 4_600_000_000, eta_seconds: null })).toBe('4.6 GB')
    expect(leftText({ remaining_bytes: 4_600_000_000, eta_seconds: 720 })).toBe('4.6 GB · 12 min')
    expect(pausedText({ resume_at: null })).toBe('Paused')
    expect(isIdle(usenet({ rate_bytes_per_second: 0, jobs: [] }))).toBe(true)
    expect(isIdle(usenet({ paused: true, rate_bytes_per_second: 0, jobs: [] }))).toBe(false)
    expect(isIdle(usenet({ rate_bytes_per_second: 0, jobs: [job({ state: 'waiting' })] }))).toBe(false)
  })

  test('low space needs a known free size below what is left', () => {
    expect(lowOnSpace({ free_bytes: null, remaining_bytes: 5 })).toBe(false)
    expect(lowOnSpace({ free_bytes: 4, remaining_bytes: 5 })).toBe(true)
    expect(lowOnSpace({ free_bytes: 5, remaining_bytes: 5 })).toBe(false)
  })

  test('job percent and word', () => {
    expect(jobPercent(job({ state: 'completed' }))).toBe(100)
    expect(jobPercent(job({ total_bytes: null }))).toBeNull()
    expect(jobPercent(job({ total_bytes: 200, remaining_bytes: 50 }))).toBe(75)
    expect(jobPercent(job({ total_bytes: 200, remaining_bytes: 500 }))).toBe(0)
    expect(jobWord(job({ state: 'checking', step: 'Par2' }))).toEqual({ word: 'Checking · PAR2', tone: 'muted' })
    expect(jobWord(job({ state: 'checking', step: 'Verifying' })).word).toBe('Checking · Verifying')
    expect(jobWord(job({ state: 'checking', step: 'Checking' })).word).toBe('Checking')
    expect(jobWord(job({ state: 'checking', step: null })).word).toBe('Checking')
    expect(jobWord(job({ state: 'waiting' })).tone).toBe('warning')
    expect(jobWord(job({ state: 'failed' })).tone).toBe('negative')
    expect(orderedJobs([job({ id: 'a', state: 'completed' }), job({ id: 'b', state: 'waiting' }), job({ id: 'c', state: 'failed' }), job({ id: 'd' })]).map((j) => j.id)).toEqual(['b', 'd', 'a', 'c'])
  })

  test('only servers that sign in to one host as one user share an account', () => {
    const own = (s: UsenetServer) => ({ ...s, connections: s.connections.limit })
    const a = server({}), b = server({ key: 'k2', port: 119 })
    expect(sharedAccounts([a, b].map(own))).toEqual([{ key: 'news.example|me', text: 'Newshosting: 50 connections across 2 servers' }])
    expect(sharedAccounts([a, server({ key: 'k3', username: 'other' })].map(own))).toEqual([])
    expect(sharedAccounts([a, server({ key: 'k4', host: 'NEWS.example' })].map(own))).toHaveLength(1)
  })

  test('the smallest limit the server takes is 100 KiB/s', () => expect(MIN_SPEED_LIMIT).toBe(102_400))
})

describe('Sparkline', () => {
  test('draws a line with a label, an area while it moves, and a flat mark while it does not', () => {
    const { container, rerender } = render(<Sparkline values={[0, 5, 10]} label="Speed now 10" />)
    expect(screen.getByRole('img', { name: 'Speed now 10' })).toBeTruthy()
    expect(container.querySelector('.sparkline-area')).not.toBeNull()
    rerender(<Sparkline values={[0, 0, 0]} label="Speed now 0" />)
    expect(container.querySelector('.sparkline-area')).toBeNull()
    expect(container.querySelector('svg')).toHaveAttribute('data-flat')
  })

  test('a long history is averaged down to a calm line', () => {
    const { container } = render(<Sparkline values={Array.from({ length: 300 }, (_, i) => i)} label="Long" />)
    const points = container.querySelector('.sparkline-line')!.getAttribute('d')!.match(/[ML]/g)!
    expect(points.length).toBeLessThanOrEqual(60)
  })
})
