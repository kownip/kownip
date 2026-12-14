import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import type { components } from '@kow/shared'
import { PagesMount } from '../../testMount'
import { adminPath } from '../../router'
import { browserZone, dayText, rangeStart } from './insightsModel'

type S = components['schemas']

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

/** A fake moss: one handler per path. It keeps every insights address it was asked for. */
function stub(routes: Record<string, () => Response>) {
  const asked: URL[] = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      const u = new URL(String(url), 'http://moss')
      if (u.pathname.startsWith('/api/v1/admin/insights/')) asked.push(u)
      if (u.pathname === '/api/v1/libraries') return json({ items: [{ id: 'l1', name: 'Films', kind: 'movies', storage_type: 'local', root_path: '/m', scan_interval_s: 0, created_at: '2026-01-01T00:00:00Z' }] })
      if (u.pathname === '/api/v1/admin/users') return json({ items: [{ id: 'u1', username: 'ada', display_name: 'Ada', is_admin: false }], next_cursor: null })
      const handler = routes[u.pathname]
      return handler ? handler() : json({ error: { code: 'not_found', message: 'x' } }, 404)
    }),
  )
  return asked
}

function renderAt(path: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={[adminPath(path)]}>
        <PagesMount />
      </MemoryRouter>
    </QueryClientProvider>,
  )
}

const range = (over: Partial<S['InsightsRange']> = {}): S['InsightsRange'] => ({
  from: '2026-11-15T00:00:00Z', to: '2026-12-14T12:00:00Z', tz: 'UTC', bucket: 'day', history_since: '2026-01-01T00:00:00Z', ...over,
})

const bucket = (start: string, over: Partial<S['InsightsPlayback']['series'][number]> = {}) => ({
  start, movie_plays: 0, episode_plays: 0, movie_watch_ms: 0, episode_watch_ms: 0, direct_plays: 0, transcode_plays: 0, direct_watch_ms: 0, transcode_watch_ms: 0, people: 0, ...over,
})

const playback = (over: Partial<S['InsightsPlayback']> = {}): S['InsightsPlayback'] => ({
  range: range(),
  summary: { plays: 12, movie_plays: 5, episode_plays: 7, watch_ms: 12_000_000, completed: 9, peak_streams: 4, peak_at: '2026-12-01T20:00:00Z' },
  series: [
    bucket('2026-12-12T00:00:00Z', { movie_plays: 2, episode_plays: 3, people: 2 }),
    bucket('2026-12-13T00:00:00Z', { movie_plays: 3, episode_plays: 4, people: 3 }),
  ],
  hours: Array.from({ length: 168 }, (_, i) => (i === 20 ? 5 : 0)),
  peaks: [{ day: '2026-12-01', peak_streams: 4, peak_transcodes: 1, peak_bytes_per_s: 1_000_000, bytes: 5_000_000_000 }],
  ...over,
})

const heat: S['InsightsTitleRef'] = { kind: 'movie', id: 'm1', title: 'Heat', year: 1995 }
const show: S['InsightsTitleRef'] = { kind: 'series', id: 's1', title: 'Severance', year: 0 }

const tile = (name: string) => screen.getByRole('group', { name })

test('the playback tab shows its figures and charts, and asks for the range, time zone and filters in the address', async () => {
  const asked = stub({ '/api/v1/admin/insights/playback': () => json(playback()) })
  renderAt('/insights?range=7d&library=l1&user=u1')
  await screen.findByRole('region', { name: 'Overview' })
  expect(within(tile('Plays')).getByText('12')).toBeInTheDocument()
  expect(within(tile('Plays')).getByText('5 movies · 7 episodes')).toBeInTheDocument()
  expect(within(tile('Watch time')).getByText('3 h 20 min')).toBeInTheDocument()
  expect(within(tile('Completion rate')).getByText('75%')).toBeInTheDocument()
  expect(within(tile('Peak streams')).getByText('4')).toBeInTheDocument()
  expect(screen.getByRole('figure', { name: 'Plays per day, movies and episodes' })).toBeInTheDocument()
  expect(screen.getByRole('figure', { name: 'Plays by hour of the week' })).toBeInTheDocument()
  expect(screen.getByRole('figure', { name: 'People who played something per day' })).toBeInTheDocument()
  expect(screen.getByRole('figure', { name: 'Most streams open at once per day, whole server' })).toBeInTheDocument()
  expect(screen.getByRole('region', { name: 'Peak streams' })).toHaveTextContent('the library and user filters do not apply')

  const call = asked[0]!
  expect(call.pathname).toBe('/api/v1/admin/insights/playback')
  expect(call.searchParams.get('from')).toBe(rangeStart('7d', new Date()))
  expect(call.searchParams.get('tz')).toBe(browserZone())
  expect(call.searchParams.get('library_id')).toBe('l1')
  expect(call.searchParams.get('user_id')).toBe('u1')
  expect(call.searchParams.has('to')).toBe(false)
  // the filters show what the address chose, by name
  expect(await screen.findByRole('button', { name: 'Library: Films' })).toBeInTheDocument()
  expect(await screen.findByRole('button', { name: 'User: Ada' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: '7 days', pressed: true })).toBeInTheDocument()
  // a filter differs from its default, so the page offers Reset
  expect(screen.getByRole('button', { name: 'Reset' })).toBeInTheDocument()
})

test('the default range is the last 30 days with no filters', async () => {
  const asked = stub({ '/api/v1/admin/insights/playback': () => json(playback()) })
  renderAt('/insights')
  await screen.findByRole('region', { name: 'Overview' })
  expect(asked[0]!.searchParams.get('from')).toBe(rangeStart('30d', new Date()))
  expect(asked[0]!.searchParams.has('library_id')).toBe(false)
  expect(asked[0]!.searchParams.has('user_id')).toBe(false)
  expect(asked[0]!.searchParams.has('to')).toBe(false)
  expect(screen.getByRole('button', { name: '30 days', pressed: true })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Time zone: ' + (browserZone().replaceAll('_', ' ').split('/').pop() ?? '') })).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Reset' })).not.toBeInTheDocument()
  expect(screen.getByRole('heading', { level: 1, name: 'Insights' })).toBeInTheDocument()
  expect(screen.getByRole('tabpanel')).toHaveAccessibleName('Playback')
})

test('choosing a range preset asks again for that range', async () => {
  const asked = stub({ '/api/v1/admin/insights/playback': () => json(playback()) })
  renderAt('/insights')
  await screen.findByRole('region', { name: 'Overview' })
  fireEvent.click(screen.getByRole('button', { name: '90 days' }))
  await waitFor(() => expect(asked.at(-1)!.searchParams.get('from')).toBe(rangeStart('90d', new Date())))
  expect(screen.getByRole('button', { name: '90 days', pressed: true })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: '30 days', pressed: false })).toBeInTheDocument()
})

test('a Custom range sends the start of its first day and the end of its last day, in the chosen time zone', async () => {
  const asked = stub({ '/api/v1/admin/insights/playback': () => json(playback()) })
  renderAt('/insights?range=custom&from=2026-11-01&to=2026-11-30&tz=Asia/Tokyo')
  await screen.findByRole('region', { name: 'Overview' })
  const call = asked.at(-1)!
  expect(call.searchParams.get('from')).toBe('2026-10-31T15:00:00.000Z')
  expect(call.searchParams.get('to')).toBe('2026-11-30T15:00:00.000Z')
  expect(call.searchParams.get('tz')).toBe('Asia/Tokyo')
  expect(screen.getByRole('button', { name: 'Custom', pressed: true })).toBeInTheDocument()
  expect(screen.getByLabelText('First day')).toHaveValue('2026-11-01')
  expect(screen.getByLabelText('Last day')).toHaveValue('2026-11-30')

  fireEvent.change(screen.getByLabelText('First day'), { target: { value: '2026-11-10' } })
  await waitFor(() => expect(asked.at(-1)!.searchParams.get('from')).toBe('2026-11-09T15:00:00.000Z'))
})

test('choosing Custom shows the days of the range before it, and a last day of today leaves the end to moss', async () => {
  const asked = stub({ '/api/v1/admin/insights/playback': () => json(playback()) })
  renderAt('/insights?range=7d')
  await screen.findByRole('region', { name: 'Overview' })
  fireEvent.click(screen.getByRole('button', { name: 'Custom' }))
  expect(await screen.findByLabelText('First day')).toHaveValue(dayText(new Date(rangeStart('7d', new Date())), browserZone()))
  expect(screen.getByLabelText('Last day')).toHaveValue(dayText(new Date(), browserZone()))
  const call = asked.at(-1)!
  expect(call.searchParams.get('from')).toBe(rangeStart('7d', new Date()))
  expect(call.searchParams.has('to')).toBe(false)
})

test('choosing a time zone asks for the range cut in that zone', async () => {
  const asked = stub({ '/api/v1/admin/insights/playback': () => json(playback()) })
  renderAt('/insights')
  await screen.findByRole('region', { name: 'Overview' })
  fireEvent.click(screen.getByRole('button', { name: /^Time zone: / }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Pacific/Honolulu' }))
  await waitFor(() => expect(asked.at(-1)!.searchParams.get('tz')).toBe('Pacific/Honolulu'))
  expect(asked.at(-1)!.searchParams.get('from')).toBe(rangeStart('30d', new Date(), 'Pacific/Honolulu'))
  expect(screen.getByRole('button', { name: 'Time zone: Honolulu' })).toBeInTheDocument()
})

test('Reset clears the range, the time zone and the filters, and keeps the tab', async () => {
  const asked = stub({ '/api/v1/admin/insights/titles': () => json({ range: range(), sort: 'plays', movies: [], shows: [], libraries: [], unfinished: [] }) })
  renderAt('/insights?tab=titles&range=custom&from=2026-11-01&to=2026-11-30&tz=Pacific/Honolulu&library=l1&user=u1')
  await screen.findByText('Nobody played a movie in this range.')
  expect(asked.at(-1)!.searchParams.get('user_id')).toBe('u1')
  fireEvent.click(screen.getByRole('button', { name: 'Reset' }))
  await waitFor(() => expect(asked.at(-1)!.searchParams.get('from')).toBe(rangeStart('30d', new Date())))
  const call = asked.at(-1)!
  expect(call.pathname).toBe('/api/v1/admin/insights/titles')
  expect(call.searchParams.get('tz')).toBe(browserZone())
  expect(call.searchParams.has('to')).toBe(false)
  expect(call.searchParams.has('library_id')).toBe(false)
  expect(call.searchParams.has('user_id')).toBe(false)
  expect(screen.getByRole('button', { name: '30 days', pressed: true })).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: 'Reset' })).not.toBeInTheDocument()
  expect(screen.getByRole('tab', { name: 'Titles' })).toHaveAttribute('aria-selected', 'true')
})

test('with no history yet the tab says that recording starts now', async () => {
  stub({ '/api/v1/admin/insights/playback': () => json(playback({ range: range({ history_since: null }) })) })
  renderAt('/insights')
  expect(await screen.findByRole('note')).toHaveTextContent('No playback has been recorded yet. kownip records each playback session from now on')
})

test('a range that starts before the history says when the history starts', async () => {
  stub({ '/api/v1/admin/insights/playback': () => json(playback({ range: range({ history_since: '2026-12-10T08:00:00Z' }) })) })
  renderAt('/insights')
  expect(await screen.findByRole('note')).toHaveTextContent('Playback history starts on Dec 10, 2026. Nothing was recorded before that date')
})

test('a range inside the history has no note', async () => {
  stub({ '/api/v1/admin/insights/playback': () => json(playback()) })
  renderAt('/insights')
  await screen.findByRole('region', { name: 'Overview' })
  expect(screen.queryByRole('note')).not.toBeInTheDocument()
})

test('an empty range says so in place of each chart', async () => {
  const empty = playback({
    summary: { plays: 0, movie_plays: 0, episode_plays: 0, watch_ms: 0, completed: 0, peak_streams: 0, peak_at: null },
    series: [bucket('2026-12-12T00:00:00Z'), bucket('2026-12-13T00:00:00Z')],
    hours: Array.from({ length: 168 }, () => 0),
    peaks: [],
  })
  stub({ '/api/v1/admin/insights/playback': () => json(empty) })
  renderAt('/insights')
  await screen.findByRole('region', { name: 'Overview' })
  expect(within(tile('Completion rate')).getByText('—')).toBeInTheDocument()
  expect(within(tile('Peak streams')).getByText('No peak recorded in this range')).toBeInTheDocument()
  expect(screen.getAllByText('Nobody played anything in this range.')).toHaveLength(2)
  expect(screen.getByText('No plays started in this range.')).toBeInTheDocument()
  expect(screen.getByText('The server recorded no streams in this range.')).toBeInTheDocument()
})

test('a failed answer is the tab\'s own error, with Retry', async () => {
  stub({ '/api/v1/admin/insights/playback': () => json({ error: { code: 'internal', message: 'disk gone' } }, 500) })
  renderAt('/insights')
  const alert = await screen.findByRole('alert')
  expect(alert).toHaveTextContent('Could not load the playback figures')
  expect(within(alert).getByRole('button', { name: 'Retry' })).toBeInTheDocument()
})

test('the titles tab ranks movies, shows and libraries, and the sort goes into the request', async () => {
  const titles = (sort: S['InsightsTitles']['sort']): S['InsightsTitles'] => ({
    range: range(), sort,
    movies: [{ title: heat, plays: 6, watch_ms: 7_200_000, viewers: 3, completed: 3 }],
    shows: [{ title: show, plays: 4, watch_ms: 3_600_000, viewers: 2, completed: 4 }],
    libraries: [{ id: 'l1', name: 'Films', plays: 6, watch_ms: 7_200_000, viewers: 3 }],
    unfinished: [{ title: heat, plays: 4, watch_ms: 1_000_000, viewers: 2, completed: 1 }],
  })
  const asked = stub({ '/api/v1/admin/insights/titles': () => json(titles('plays')) })
  renderAt('/insights?tab=titles')
  const movies = await screen.findByRole('list', { name: 'Movies by plays' })
  expect(within(movies).getByRole('link', { name: 'Heat (1995)' })).toHaveAttribute('href', '/title/m1')
  expect(within(movies).getByText('6 plays')).toBeInTheDocument()
  expect(within(movies).getByText('2 h · 3 viewers · 50% finished')).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Shows by plays' })).getByRole('link', { name: 'Severance' })).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Libraries by plays' })).getByText('Films')).toBeInTheDocument()
  const unfinished = screen.getByRole('list', { name: 'Titles often left unfinished' })
  expect(within(unfinished).getByText('75% unfinished')).toBeInTheDocument()
  expect(asked[0]!.searchParams.get('sort')).toBe('plays')

  fireEvent.click(screen.getByRole('radio', { name: 'Watch time' }))
  await waitFor(() => expect(asked.at(-1)!.searchParams.get('sort')).toBe('watch'))
  expect(await screen.findByRole('list', { name: 'Movies by watch time' })).toBeInTheDocument()
})

test('the library tab shows growth, coverage, the newest unplayed titles and genres', async () => {
  const library: S['InsightsLibrary'] = {
    range: range(),
    summary: { titles_played: 8, added: 4, added_played: 1, median_first_play_ms: 5_400_000, never_started: 30 },
    added: [{ start: '2026-12-12T00:00:00Z', movies: 2, shows: 1, episodes: 10, bytes: 3 * 1024 ** 3 }],
    coverage: [{ id: 'l1', name: 'Films', titles: 20, played: 5 }],
    unplayed: [{ title: heat, added_at: '2026-12-10T10:00:00Z' }],
    genres: [{ name: 'Drama', count: 7 }],
  }
  stub({ '/api/v1/admin/insights/library': () => json(library) })
  renderAt('/insights?tab=library')
  await screen.findByRole('region', { name: 'Overview' })
  expect(within(tile('Titles added')).getByText('1 played since (25%)')).toBeInTheDocument()
  expect(within(tile('Time to first play')).getByText('1 h 30 min')).toBeInTheDocument()
  expect(screen.getByRole('figure', { name: 'Movies and shows added per day' })).toBeInTheDocument()
  const coverage = screen.getByRole('list', { name: 'Share of each library played' })
  expect(within(coverage).getByText('25%')).toBeInTheDocument()
  expect(within(coverage).getByText('5 of 20 titles played')).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Newest unplayed titles' })).getByRole('link', { name: 'Heat (1995)' })).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Plays by genre' })).getByText('7 plays')).toBeInTheDocument()
})

test('the people tab has a row per person with a Live pill for who is watching now', async () => {
  const people: S['InsightsPeople'] = {
    range: range(),
    summary: { active_users: 2, plays: 9, watch_ms: 9_000_000 },
    users: [
      { id: 'u1', name: 'Ada Lovelace', plays: 6, watch_ms: 7_200_000, direct_pct: 50, completed_pct: 83.3, last_seen_at: '2026-12-13T20:00:00Z', live: true, top_title: heat },
      { id: 'u2', name: 'Bob', plays: 3, watch_ms: 1_800_000, direct_pct: 100, completed_pct: 0, last_seen_at: '2026-12-01T20:00:00Z', live: false, top_title: null },
    ],
  }
  stub({ '/api/v1/admin/insights/people': () => json(people) })
  renderAt('/insights?tab=people')
  const rows = within(await screen.findByRole('list', { name: 'People by watch time' })).getAllByRole('listitem')
  expect(rows).toHaveLength(2)
  expect(rows[0]).toHaveTextContent('Ada Lovelace')
  expect(rows[0]).toHaveTextContent('AL')
  expect(rows[0]).toHaveTextContent('Live')
  expect(rows[0]).toHaveTextContent('6 plays · 50% direct · 83% finished')
  expect(within(rows[0]!).getByRole('link', { name: 'Heat (1995)' })).toBeInTheDocument()
  expect(rows[0]).toHaveTextContent('Watch time 2 h')
  expect(rows[1]).not.toHaveTextContent('Live')
  expect(rows[1]).not.toHaveTextContent('Watched most')
})

test('the devices tab shows direct play against transcode, clients, reasons, resolutions and codecs', async () => {
  const devices: S['InsightsDevices'] = {
    range: range(),
    summary: { sessions: 10, direct: 7, transcode: 3 },
    clients: [{ name: 'Safari', sessions: 6, transcode: 2, last_seen_at: '2026-12-13T20:00:00Z' }],
    reasons: [{ name: 'Audio codec not supported', count: 3 }],
    resolutions: [{ name: '2160p', sessions: 4, transcode: 3 }],
    codecs: [{ name: 'hevc', sessions: 4, transcode: 3 }],
  }
  stub({ '/api/v1/admin/insights/devices': () => json(devices) })
  renderAt('/insights?tab=devices')
  await screen.findByRole('region', { name: 'Overview' })
  expect(within(tile('Direct play')).getByText('70%')).toBeInTheDocument()
  expect(within(tile('Transcode')).getByText('3 sessions')).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Clients by sessions' })).getByText(/2 transcoded \(33%\)/)).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Transcode reasons by sessions' })).getByText('Audio codec not supported')).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Sessions by source resolution' })).getByText('2160p')).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Sessions by source video codec' })).getByText('hevc')).toBeInTheDocument()
})

test('the bandwidth tab shows totals, a chart per day that switches to peak speed, and data per person', async () => {
  const bandwidth: S['InsightsBandwidth'] = {
    range: range(),
    summary: { bytes: 10 * 1024 ** 3, daily_avg_bytes: 5 * 1024 ** 3, peak_bytes_per_s: 2 * 1024 ** 2, peak_day: '2026-12-01' },
    days: [
      { day: '2026-12-01', peak_streams: 2, peak_transcodes: 0, peak_bytes_per_s: 2 * 1024 ** 2, bytes: 6 * 1024 ** 3 },
      { day: '2026-12-02', peak_streams: 1, peak_transcodes: 0, peak_bytes_per_s: 1024 ** 2, bytes: 4 * 1024 ** 3 },
    ],
    users: [{ id: 'u1', name: 'Ada', bytes: 8 * 1024 ** 3 }],
  }
  stub({ '/api/v1/admin/insights/bandwidth': () => json(bandwidth) })
  renderAt('/insights?tab=bandwidth')
  await screen.findByRole('region', { name: 'Overview' })
  expect(within(tile('Data sent')).getByText('10.0 GB')).toBeInTheDocument()
  expect(within(tile('Daily average')).getByText('Over 2 days with a record')).toBeInTheDocument()
  expect(within(tile('Peak speed')).getByText('2.0 MB/s')).toBeInTheDocument()
  expect(screen.getByRole('figure', { name: 'Data sent per day, whole server' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('radio', { name: 'Peak speed' }))
  expect(screen.getByRole('figure', { name: 'Peak send speed per day, whole server' })).toBeInTheDocument()
  expect(within(screen.getByRole('list', { name: 'Data received per person' })).getByText('8.0 GB')).toBeInTheDocument()
})

test('the problems tab shows issues and failed starts, and links the recent issues to the Issues page', async () => {
  const problems: S['InsightsProblems'] = {
    range: range(),
    summary: { reported: 3, open: 2, failed_starts: 4, sessions: 40 },
    series: [{ start: '2026-12-12T00:00:00Z', reported: 1, failed_starts: 2 }, { start: '2026-12-13T00:00:00Z', reported: 2, failed_starts: 2 }],
    codes: [{ name: 'playback_failed', count: 3 }],
    recent: [{ id: 'i1', code: 'playback_failed', title: 'The video stopped', reporter: 'Ada', status: 'open', created_at: '2026-12-13T20:00:00Z' }],
    failed_starts: [{ user: 'Bob', title: 'Severance S1E2', client_name: 'Safari', mode: 'transcode', started_at: '2026-12-13T21:00:00Z' }],
  }
  stub({ '/api/v1/admin/insights/problems': () => json(problems) })
  renderAt('/insights?tab=problems')
  await screen.findByRole('region', { name: 'Overview' })
  expect(within(tile('Failed starts')).getByText('10% of 40 sessions')).toBeInTheDocument()
  expect(screen.getByRole('figure', { name: 'Issues reported and failed starts per day' })).toBeInTheDocument()
  const recent = screen.getByRole('list', { name: 'Recent issues' })
  expect(within(recent).getByRole('link', { name: 'The video stopped' })).toHaveAttribute('href', '/admin/issues')
  expect(within(recent).getByText('Open')).toBeInTheDocument()
  const failed = screen.getByRole('list', { name: 'Recent failed starts' })
  expect(within(failed).getByText('Severance S1E2')).toBeInTheDocument()
  expect(within(failed).getByText('Bob · Safari')).toBeInTheDocument()
  expect(within(failed).getByText('Transcode')).toBeInTheDocument()
})

test('the open tab is kept in the address, and a click on another tab asks for its figures', async () => {
  const asked = stub({
    '/api/v1/admin/insights/playback': () => json(playback()),
    '/api/v1/admin/insights/devices': () => json({ range: range(), summary: { sessions: 0, direct: 0, transcode: 0 }, clients: [], reasons: [], resolutions: [], codecs: [] }),
  })
  renderAt('/insights')
  await screen.findByRole('region', { name: 'Overview' })
  fireEvent.click(screen.getByRole('tab', { name: 'Devices' }))
  expect(await screen.findByText('No client played anything in this range.')).toBeInTheDocument()
  expect(asked.map((u) => u.pathname)).toContain('/api/v1/admin/insights/devices')
  expect(screen.getByRole('tab', { name: 'Devices' })).toHaveAttribute('aria-selected', 'true')
  expect(screen.getByRole('tabpanel')).toHaveAccessibleName('Devices')
})
