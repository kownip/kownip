import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { PagesMount } from '../testMount'
import { adminPath } from '../router'

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  localStorage.clear()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

/** The addresses asked for, in order, with their query strings. */
let asked: string[] = []

function stub(routes: Record<string, () => Response>) {
  asked = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      asked.push(String(url))
      const handler = routes[String(url).split('?')[0] ?? '']
      return handler ? handler() : json({ error: { code: 'not_found', message: 'x' } }, 404)
    }),
  )
}

function renderDashboard() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath('/dashboard')]}>
        <PagesMount />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const library = {
  id: 'l1', name: 'Films', kind: 'movies', storage_type: 'local',
  root_path: '/media/films', scan_interval_s: 0, created_at: '2026-01-01T00:00:00Z',
  last_scan_at: '2026-01-01T00:00:00Z',
}
const shows = { ...library, id: 'l2', name: 'Series', kind: 'shows', root_path: '/media/series' }

const counts = { library_id: 'l1', movies: 12, series: 0, seasons: 0, episodes: 0, files: 14, unprobed: 0, unmatched: 0, size_bytes: 0 }
const showCounts = { library_id: 'l2', movies: 0, series: 3, seasons: 5, episodes: 40, files: 41, unprobed: 0, unmatched: 0, size_bytes: 0 }

const job = {
  id: 'j1', kind: 'scan', key: 'l1', state: 'succeeded', started_at: '2026-01-01T00:00:00Z',
  tasks: { total: 3, done: 3, failed: 0 },
  // a finished job keeps its last progress; the result must win
  progress: { phase: 'cleaning', found: 3, to_probe: 3, probed: 3 },
  result: { found: 3, added: 3, updated: 0, unchanged: 0, restored: 0, removed: 0, purged: 0, failed: [] },
}

const body = (over: Record<string, unknown> = {}) => ({
  generated_at: '2026-01-01T00:00:00Z',
  unavailable: [],
  health: { status: 'ok' },
  server: { version: 'dev', spec_version: '0.6.0', uptime_s: 3700, started_at: '2026-01-01T00:00:00Z' },
  libraries: [library],
  library_counts: [counts],
  jobs: { running: 0, paused: 0, queued: 0, recent: [job] },
  activity: { dropped: 0, recent: [] },
  ...over,
})

const dashboard = (over: Record<string, unknown> = {}) => ({ '/api/v1/admin/dashboard': () => json(body(over)) })

/** A metrics history of `n` buckets, the last ones taken (oldest first) and the rest missed. */
const history = (stepS: number, n: number, taken: Record<string, unknown>[]) => ({
  window_s: stepS * n,
  step_s: stepS,
  samples: Array.from({ length: n }, (_, i) => {
    const s = taken[i - (n - taken.length)]
    return s ? { time: new Date(Date.UTC(2026, 0, 1, 12, 0) - (n - 1 - i) * stepS * 1000).toISOString(), cpu: { process_pct: 1 }, net: { out_bytes_per_s: 0 }, ...s } : null
  }),
})

const range = { from: '2026-01-01T00:00:00Z', to: '2026-01-08T00:00:00Z', tz: 'UTC', bucket: 'day', history_since: '2025-12-01T00:00:00Z' }
const day = (start: string, over: Record<string, unknown> = {}) => ({
  start, movie_plays: 0, episode_plays: 0, movie_watch_ms: 0, episode_watch_ms: 0, direct_plays: 0, direct_stream_plays: 0, transcode_plays: 0,
  direct_watch_ms: 0, direct_stream_watch_ms: 0, transcode_watch_ms: 0, people: 0, ...over,
})
const stat = (id: string, title: string, plays: number, kind = 'movie') => ({ title: { kind, id, title, year: 2000 }, plays, watch_ms: plays * 60_000, viewers: 1, completed: plays })

const tile = (name: string) => screen.getByRole('group', { name })
const region = (name: string | RegExp) => screen.getByRole('region', { name })
const list = (name: string) => screen.getByRole('list', { name })

test('a failed job and failed scan files are attention rows that link to the job', async () => {
  const failed = { ...job, id: 'j2', state: 'failed', error: 'disk gone', progress: undefined, result: undefined }
  const partial = { ...job, id: 'j3', result: { ...job.result, failed: [{ path: '/media/films/a.mkv', message: 'unreadable' }] } }
  stub(dashboard({ jobs: { running: 0, paused: 0, queued: 0, recent: [failed, partial] } }))
  renderDashboard()
  const attention = await screen.findByRole('region', { name: 'Needs attention' })
  expect(within(attention).getByRole('link', { name: /Scan · Films failed: disk gone/ })).toHaveAttribute('href', '/admin/jobs/j2')
  expect(within(attention).getByRole('link', { name: /1 files failed in Scan · Films/ })).toHaveAttribute('href', '/admin/jobs/j3')
  expect(within(tile('Problems')).getByText('2 errors · 0 warnings'.replace('2 errors · 0 warnings', '1 error · 1 warning'))).toBeInTheDocument()
})

test('with nothing wrong there is no Needs attention band and the Problems tile says none', async () => {
  stub(dashboard())
  renderDashboard()
  await screen.findByText('Films')
  expect(screen.queryByRole('region', { name: 'Needs attention' })).not.toBeInTheDocument()
  expect(within(tile('Problems')).getByText('0 errors · 0 warnings')).toBeInTheDocument()
})

test('an unreadable root, an unconfigured provider and a missing section need attention', async () => {
  stub(dashboard({
    unavailable: ['streams'],
    resources: { library_roots: [{ library_id: 'l1', readable: false }] },
    metadata_providers: [{ name: 'tmdb', configured: false }],
  }))
  renderDashboard()
  const attention = await screen.findByRole('region', { name: 'Needs attention' })
  expect(within(attention).getByRole('link', { name: /root folder of Films cannot be read/ })).toHaveAttribute('href', '/library/l1')
  expect(within(attention).getByRole('link', { name: /Metadata provider tmdb is not configured/ })).toHaveAttribute('href', '/admin/settings')
  expect(within(attention).getByText('Active streams could not be read')).toBeInTheDocument()
})

test('the six figures show streams, send speed, people, movies, shows and storage', async () => {
  const sized = { ...counts, size_bytes: 2 * 1024 ** 3 }
  stub({
    ...dashboard({
      libraries: [library, shows],
      library_counts: [sized, showCounts],
      streams: { active: 2, transcodes: 1, items: [] },
    }),
    '/api/v1/admin/metrics': () => json(history(10, 6, [{ net: { out_bytes_per_s: 1_000_000 } }, { net: { out_bytes_per_s: 2_500_000 } }])),
    '/api/v1/admin/insights/people': () => json({ range, summary: { active_users: 4, plays: 9, watch_ms: 1 }, users: [] }),
  })
  renderDashboard()
  await screen.findByText('Films')
  expect(within(tile('Active streams')).getByText('2')).toBeInTheDocument()
  expect(within(tile('Active streams')).getByText('2 sessions · 1 transcoding')).toBeInTheDocument()
  await waitFor(() => expect(within(tile('Egress now')).getByText('20 Mbps')).toBeInTheDocument())
  await waitFor(() => expect(within(tile('People · 24 h')).getByText('4')).toBeInTheDocument())
  expect(within(tile('Total movies')).getByText('12')).toBeInTheDocument()
  expect(within(tile('Total movies')).getByText('14 files')).toBeInTheDocument()
  expect(within(tile('Total shows')).getByText('3')).toBeInTheDocument()
  expect(within(tile('Total shows')).getByText('41 episode files')).toBeInTheDocument()
  expect(within(tile('Storage')).getByText('2.0 GB')).toBeInTheDocument()
  expect(within(tile('Storage')).getByText('55 files')).toBeInTheDocument()
})

test('the health strip names the build, uptime, database, providers and disk', async () => {
  stub(dashboard({
    resources: { data_dir: { free_bytes: 10 * 1024 ** 3, total_bytes: 100 * 1024 ** 3 }, library_roots: [{ library_id: 'l1', readable: true }] },
    metadata_providers: [{ name: 'tmdb', configured: true }],
  }))
  renderDashboard()
  await screen.findByText('Films')
  const strip = region('Server health')
  expect(within(within(strip).getByRole('group', { name: 'Version' })).getByText('dev')).toBeInTheDocument()
  expect(within(within(strip).getByRole('group', { name: 'Uptime' })).getByText('1h 1m')).toBeInTheDocument()
  expect(within(within(strip).getByRole('group', { name: 'Database' })).getByText('OK')).toBeInTheDocument()
  expect(within(within(strip).getByRole('group', { name: 'Metadata providers' })).getByText('1 of 1')).toBeInTheDocument()
  expect(within(within(strip).getByRole('group', { name: 'Data disk free' })).getByText('10.0 GB')).toBeInTheDocument()
})

test('now playing lists each open stream, and says so when nothing plays', async () => {
  stub(dashboard({
    streams: {
      active: 2, transcodes: 1,
      items: [
        { id: 's1', user: { id: 'u1', name: 'Ada' }, client: { name: 'Web' }, item: { id: 'm1', kind: 'movie', title: 'Heat', year: 1995 }, started_at: '2026-01-01T00:00:00Z', last_seen_at: '2026-01-01T00:00:00Z', idle: false, mode: 'remux', position_ms: 600_000, duration_ms: 1_200_000 },
        { id: 's2', user: { id: 'u2', name: 'Bo' }, item: { id: 'e1', kind: 'episode', title: 'Pilot', series_title: 'Lost', season: 1, episode: 1 }, started_at: '2026-01-01T00:00:00Z', last_seen_at: '2026-01-01T00:00:00Z', idle: true, mode: 'transcode' },
      ],
    },
  }))
  renderDashboard()
  const now = await screen.findByRole('region', { name: 'Now playing' })
  expect(within(now).getByText('2 streams open · 1 transcoding')).toBeInTheDocument()
  const streams = within(now).getByRole('list', { name: 'Open streams' })
  expect(within(streams).getByText('Heat (1995)').closest('li')).toHaveTextContent('Ada · WebDirect stream')
  expect(within(streams).getByRole('progressbar', { name: 'Heat (1995) playback position' })).toHaveAttribute('aria-valuenow', '50')
  expect(within(streams).getByText('Lost S1E1').closest('li')).toHaveTextContent('Idle')
})

test('now playing with no stream says nothing is playing', async () => {
  stub(dashboard({ streams: { active: 0, transcodes: 0, items: [] } }))
  renderDashboard()
  const now = await screen.findByRole('region', { name: 'Now playing' })
  expect(within(now).getByText('Nothing playing right now')).toBeInTheDocument()
  expect(within(now).getByRole('link', { name: /Insights/ })).toHaveAttribute('href', '/admin/insights')
})

test('playback activity over 24 hours reads the metrics history and names the peak; 7d reads the insights', async () => {
  stub({
    ...dashboard(),
    '/api/v1/admin/metrics': () => json(history(60, 1440, [{ streams: 1, transcodes: 0 }, { streams: 3, transcodes: 1 }, { streams: 2, transcodes: 0 }])),
    '/api/v1/admin/insights/playback': () => json({
      range, summary: { plays: 5, movie_plays: 3, episode_plays: 2, watch_ms: 1, completed: 1, peak_streams: 1, peak_at: null },
      series: [day('2026-01-01T00:00:00Z', { direct_plays: 3, direct_stream_plays: 1, transcode_plays: 2 })], hours: Array(168).fill(0), peaks: [],
    }),
  })
  renderDashboard()
  const widget = await screen.findByRole('region', { name: 'Playback activity · last 24 h' })
  expect(await within(widget).findByText('Peak 3 streams open')).toBeInTheDocument()
  expect(within(widget).getByRole('link', { name: /Insights/ })).toHaveAttribute('href', '/admin/insights')
  expect(asked.some((u) => u.startsWith('/api/v1/admin/metrics?') && u.includes('window=24h') && u.includes('step=1m'))).toBe(true)
  fireEvent.click(within(widget).getByRole('button', { name: '7d' }))
  const week = await screen.findByRole('region', { name: 'Playback activity · last 7 d' })
  expect(await within(week).findByText('5 plays')).toBeInTheDocument()
  expect(asked.some((u) => u.startsWith('/api/v1/admin/insights/playback?'))).toBe(true)
  expect(within(week).getByRole('button', { name: '7d' })).toHaveAttribute('aria-pressed', 'true')
  // the plays are split in three: direct play, direct stream and transcode
  expect(within(week).getByRole('figure', { name: 'Plays per day, direct play, direct stream and transcode' })).toBeInTheDocument()
  expect(within(week).getAllByText('Direct stream').length).toBeGreaterThan(0)
})

test('egress over 24 hours shows the total sent and the peak, and 30d reads the daily bandwidth', async () => {
  stub({
    ...dashboard(),
    '/api/v1/admin/metrics': () => json(history(60, 1440, [{ net: { out_bytes_per_s: 1_000_000 } }, { net: { out_bytes_per_s: 2_000_000 } }])),
    '/api/v1/admin/insights/bandwidth': () => json({
      range, summary: { bytes: 5 * 1024 ** 3, daily_avg_bytes: 1, peak_bytes_per_s: 12_500_000, peak_day: '2026-01-02' },
      days: [{ day: '2026-01-02', peak_streams: 1, peak_transcodes: 0, peak_bytes_per_s: 12_500_000, bytes: 5 * 1024 ** 3 }], users: [],
    }),
  })
  renderDashboard()
  const widget = await screen.findByRole('region', { name: 'Egress · last 24 h' })
  // two buckets of a minute: 3 MB/s x 60 s = 171.7 MB; the fastest bucket is 2 MB/s = 16 Mbps
  expect(await within(widget).findByText(/Total 171\.7 MB/)).toHaveTextContent('Peak 16 Mbps')
  fireEvent.click(within(widget).getByRole('button', { name: '30d' }))
  const month = await screen.findByRole('region', { name: 'Egress · last 30 d' })
  expect(await within(month).findByText(/Total 5\.0 GB/)).toHaveTextContent('Peak 100 Mbps')
  expect(within(month).getByRole('link', { name: /Insights/ })).toHaveAttribute('href', '/admin/insights?tab=bandwidth')
})

test('top titles merges movies and shows by plays, and a new range asks the insights again', async () => {
  stub({
    ...dashboard(),
    '/api/v1/admin/insights/titles': () => json({
      range, sort: 'plays', libraries: [], unfinished: [],
      movies: [stat('m1', 'Heat', 2)], shows: [stat('s1', 'Lost', 5, 'series')],
    }),
  })
  renderDashboard()
  const widget = await screen.findByRole('region', { name: 'Top titles · last 7 d' })
  const rows = await within(widget).findByRole('list', { name: 'Top titles by plays, last 7 d' })
  const items = within(rows).getAllByRole('listitem')
  expect(items[0]).toHaveTextContent('Lost (2000)')
  expect(items[0]).toHaveTextContent('5 plays')
  expect(items[1]).toHaveTextContent('Heat (2000)')
  const before = asked.filter((u) => u.startsWith('/api/v1/admin/insights/titles')).length
  fireEvent.click(within(widget).getByRole('button', { name: 'All' }))
  expect(await screen.findByRole('region', { name: 'Top titles · all time' })).toBeInTheDocument()
  await waitFor(() => expect(asked.filter((u) => u.startsWith('/api/v1/admin/insights/titles')).length).toBe(before + 1))
})

test('most active people ranks by watch time with plays and time', async () => {
  const user = (id: string, name: string, plays: number, watch: number) => ({
    id, name, plays, watch_ms: watch, direct_pct: 100, completed_pct: 0, last_seen_at: '2026-01-01T00:00:00Z', live: false, top_title: null,
  })
  stub({
    ...dashboard(),
    '/api/v1/admin/insights/people': () => json({ range, summary: { active_users: 2, plays: 4, watch_ms: 1 }, users: [user('u1', 'Ada', 3, 180_000), user('u2', 'Bo', 1, 60_000)] }),
  })
  renderDashboard()
  const widget = await screen.findByRole('region', { name: 'Most active people · last 7 d' })
  const rows = await within(widget).findByRole('list', { name: 'People by watch time, last 7 d' })
  expect(within(rows).getAllByRole('listitem')[0]).toHaveTextContent('Ada')
  expect(within(rows).getAllByRole('listitem')[0]).toHaveTextContent('3 plays · 3 min')
})

test('a chart that cannot load shows its own error and the rest of the page stays', async () => {
  stub({ ...dashboard(), '/api/v1/admin/metrics': () => json({ error: { code: 'internal', message: 'boom' } }, 500) })
  renderDashboard()
  const widget = await screen.findByRole('region', { name: 'Playback activity · last 24 h' })
  expect(await within(widget).findByRole('alert')).toHaveTextContent('Could not load the playback activity')
  expect(screen.getByRole('region', { name: 'Libraries' })).toBeInTheDocument()
})

test('libraries show counts, size and what is left to probe or match, with thousands separators', async () => {
  const big = { ...counts, movies: 12345, files: 123456, unprobed: 1200, unmatched: 3400, size_bytes: 3 * 1024 ** 3 }
  stub(dashboard({ library_counts: [big] }))
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(within(libs).getByText('12,345 movies · 123,456 files')).toBeInTheDocument()
  expect(within(libs).getByText('1,200 not probed')).toBeInTheDocument()
  expect(within(libs).getByText('3.0 GB')).toBeInTheDocument()
  expect(screen.getByRole('link', { name: /1,200 not probed in Films/ })).toBeInTheDocument()
})

test('libraries unavailable shows an error in the widget and in attention, and the jobs still render', async () => {
  const b = body({ unavailable: ['libraries', 'library_counts'] })
  delete (b as Record<string, unknown>).libraries
  delete (b as Record<string, unknown>).library_counts
  stub({ '/api/v1/admin/dashboard': () => json(b) })
  renderDashboard()
  const libs = await screen.findByRole('region', { name: 'Libraries' })
  expect(await within(libs).findByRole('alert')).toHaveTextContent('Libraries could not be loaded.')
  expect(within(region('Needs attention')).getByText('The library list could not be loaded')).toBeInTheDocument()
  // without the library list a job keeps its id rather than claiming its library was removed
  expect(within(list('Recent jobs')).getByRole('link', { name: 'Scan · l1' })).toBeInTheDocument()
})

test('users lists the accounts, the most recently seen first', async () => {
  const user = (id: string, name: string, seen: string | null, admin = false) => ({
    id, username: name, display_name: '', is_admin: admin, disabled: false, created_at: '', updated_at: '', email: null, email_verified: false,
    last_seen_at: seen, library_ids: [], permissions: [],
  })
  stub({
    ...dashboard(),
    '/api/v1/admin/users': () => json({ items: [user('u1', 'old', '2025-01-01T00:00:00Z'), user('u2', 'new', '2026-01-01T00:00:00Z', true), user('u3', 'never', null)] }),
  })
  renderDashboard()
  const widget = await screen.findByRole('region', { name: 'Users' })
  const rows = await within(widget).findByRole('list', { name: 'Users, most recently seen first' })
  const items = within(rows).getAllByRole('listitem')
  expect(items[0]).toHaveTextContent('new')
  expect(items[0]).toHaveTextContent('Administrator')
  expect(within(items[0]!).getByRole('link', { name: 'new' })).toHaveAttribute('href', '/admin/users/u2')
  expect(items[2]).toHaveTextContent('Never signed in')
  expect(within(widget).getByText('3 accounts · 1 administrator')).toBeInTheDocument()
})

test('recent activity names who watched which title and how far, and shows a running job with its bar', async () => {
  const running = {
    ...job, id: 'j9', state: 'running', result: undefined,
    tasks: { total: 4, done: 2, failed: 0 },
    progress: { phase: 'probing', found: 10, to_probe: 4, probed: 2 },
  }
  stub(dashboard({
    jobs: { running: 1, paused: 0, queued: 0, recent: [running, job] },
    watching: {
      items: [
        { user: { id: 'u1', name: 'Ada' }, item: { id: 'e1', kind: 'episode', title: 'Pilot', series_title: 'Lost', season: 1, episode: 1 }, position_ms: 600_000, duration_ms: 2_400_000, watched: false, updated_at: '2026-01-01T00:00:00Z' },
        { user: { id: 'u2', name: 'Bo' }, item: { id: 'm1', kind: 'movie', title: 'Heat', year: 1995 }, position_ms: 0, watched: true, updated_at: '2026-01-01T00:00:00Z' },
      ],
    },
  }))
  renderDashboard()
  const widget = await screen.findByRole('region', { name: 'Recent activity' })
  const watched = within(widget).getByRole('list', { name: 'Recently watched' })
  expect(within(watched).getByText('Lost S1E1 · Pilot').closest('li')).toHaveTextContent('Watched to 10:00')
  expect(within(watched).getByText('Lost S1E1 · Pilot').closest('li')).toHaveTextContent('Ada')
  expect(within(watched).getByText('Heat (1995)').closest('li')).toHaveTextContent('Finished')
  const jobs = within(widget).getByRole('list', { name: 'Recent jobs' })
  expect(within(jobs).getAllByRole('link', { name: 'Scan · Films' })[0]).toHaveAttribute('href', '/admin/jobs/j9')
  expect(within(jobs).getByRole('progressbar', { name: 'Scan · Films progress' })).toHaveAttribute('aria-valuenow', '50')
})

test('an unreachable moss shows one error', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => { throw new TypeError('network') }))
  renderDashboard()
  expect(await screen.findByRole('alert')).toHaveTextContent('Could not load the dashboard: unreachable')
})

test('a 500 without an error code reads as HTTP 500', async () => {
  stub({ '/api/v1/admin/dashboard': () => json({ error: { message: 'boom' } }, 500) })
  renderDashboard()
  expect(await screen.findByRole('alert')).toHaveTextContent('Could not load the dashboard: HTTP 500')
})

const libraryInsights = {
  range,
  summary: { titles_played: 1, added: 2, added_played: 1, median_first_play_ms: null, never_started: 0 },
  added: [], coverage: [{ id: 'l1', name: 'Films', titles: 4, played: 1 }], unplayed: [],
  first_play: [{ name: 'day', count: 1 }, { name: 'week', count: 0 }, { name: 'month', count: 0 }, { name: 'longer', count: 0 }, { name: 'never', count: 1 }],
  genres: [{ name: 'Drama', count: 7 }],
  ratings: [{ name: 'TV-MA', count: 5 }],
  decades: [{ name: '1990s', count: 3 }],
}

const PINS_KEY = 'kow.admin.dashboard.pins'

test('with nothing pinned the dashboard has no Pinned from Insights area', async () => {
  localStorage.removeItem(PINS_KEY)
  stub(dashboard())
  renderDashboard()
  await screen.findByRole('region', { name: /^Libraries/ })
  expect(screen.queryByRole('region', { name: 'Pinned from Insights' })).not.toBeInTheDocument()
  expect(asked.some((u) => u.startsWith('/api/v1/admin/insights/library'))).toBe(false)
})

test('cards pinned from Insights fill the Pinned from Insights area, and each one can be removed', async () => {
  localStorage.setItem(PINS_KEY, JSON.stringify(['ratings', 'viewing-time', 'not-a-card']))
  stub({
    ...dashboard(),
    '/api/v1/admin/insights/library': () => json(libraryInsights),
    '/api/v1/admin/insights/playback': () => json({
      range, summary: {}, series: [], hours: [], peaks: [],
      by_hour: Array.from({ length: 24 }, (_, i) => (i === 20 ? 4 : 0)), by_weekday: [4, 0, 0, 0, 0, 0, 0],
    }),
  })
  renderDashboard()
  const area = await screen.findByRole('region', { name: 'Pinned from Insights' })
  // in the order they were pinned; the id this version does not know is dropped
  const titles = within(area).getAllByRole('heading', { level: 2 }).map((h) => h.textContent)
  expect(titles).toEqual(['Pinned from Insights', 'Plays by content rating · last 30 days', 'Viewing time · last 30 days'])
  expect(await within(area).findByRole('list', { name: 'Plays by content rating' })).toHaveTextContent('TV-MA5 plays')
  expect(await within(area).findByRole('figure', { name: 'Plays by hour of the day' })).toBeInTheDocument()

  fireEvent.click(within(area).getByRole('button', { name: 'Remove Plays by content rating from the dashboard' }))
  await waitFor(() => expect(within(area).queryByRole('list', { name: 'Plays by content rating' })).not.toBeInTheDocument())
  expect(JSON.parse(localStorage.getItem(PINS_KEY) ?? '[]')).toEqual(['viewing-time'])
  fireEvent.click(within(area).getByRole('button', { name: 'Remove Viewing time from the dashboard' }))
  await waitFor(() => expect(screen.queryByRole('region', { name: 'Pinned from Insights' })).not.toBeInTheDocument())
  expect(JSON.parse(localStorage.getItem(PINS_KEY) ?? '[]')).toEqual([])
})

test('a pinned card that cannot load shows its own error and the rest of the page stays', async () => {
  localStorage.setItem(PINS_KEY, JSON.stringify(['genres']))
  stub({ ...dashboard(), '/api/v1/admin/insights/library': () => json({ error: { code: 'internal', message: 'x' } }, 500) })
  renderDashboard()
  const area = await screen.findByRole('region', { name: 'Pinned from Insights' })
  expect(await within(area).findByRole('alert')).toHaveTextContent('Could not load the plays by genre card')
  expect(region(/^Libraries/)).toBeInTheDocument()
})
