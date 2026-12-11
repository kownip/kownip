// The title page's searches: Search Monitored and Search Movie (a job, followed in a toast), an episode's Automatic
// Search, and Manual Search (the release table and its grabs).
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { PlayContext } from '../player/context'
import { SessionContext, type LoungeSession } from '../lounge/session'
import { LoungeContext } from '../lounge/useLounge'
import { TitleDetail } from './TitleDetail'
import { type LoadedTitle, loadSeriesEpisodes } from '../queries/titleCalls'
import { ReleaseSearch } from './ReleaseSearch'
import { searchTiming } from './searches'
import type { FoundRelease, GrabTarget, ReleaseSearchResult } from '../queries/releases'
import { acquisitionClient } from '../testAcquisition'

vi.mock('../queries/titleCalls', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../queries/titleCalls')>()),
  loadSeriesEpisodes: vi.fn(),
  loadSeriesProgress: vi.fn(async () => ({ items: [] })),
  loadContinue: vi.fn(async () => ({ items: [] })),
  loadLibrary: vi.fn(async () => ({ id: 'l1', name: 'Shows' })),
  loadMore: vi.fn(async () => []),
  loadEpisode: vi.fn(async () => { throw new Error('not found') }),
}))

const movie = { kind: 'movie', movie: { id: 'm1', library_id: 'l1', title: 'Dune', year: 2021, external_ids: { tmdb: '438631', imdb: 'tt1160419' }, genres: [], runtime_s: 7000, files: [{ id: 'f1', playable: true, tracks: [] }], spoken_languages: [], production_companies: [], production_countries: [], keywords: [], ratings: [] } } as unknown as LoadedTitle
const series = { kind: 'series', series: { id: 's1', library_id: 'l1', title: 'Ashfall', year: 2024, external_ids: { tvdb: '81189', tmdb: '1396' }, genres: [], seasons: [{ id: 'se1', number: 1 }], ratings: [] } } as unknown as LoadedTitle

// Episode 1 is held; 2 and 3 are not (3 is not monitored); 4 has not aired.
const guide = {
  seasons: [{ number: 1, title: 'Season 1' }],
  items: [
    { id: 'e1', series_id: 's1', season_number: 1, number: 1, title: 'Pilot', availability: 'available', playable: true, files: [] },
    { id: 'e2', series_id: 's1', season_number: 1, number: 2, title: 'Second', availability: 'missing' },
    { id: 'e3', series_id: 's1', season_number: 1, number: 3, title: 'Third', availability: 'missing' },
    { id: 'e4', series_id: 's1', season_number: 1, number: 4, title: 'Fourth', availability: 'unaired' },
  ],
}
const flags = {
  id: 's1', monitored: true,
  seasons: [{ id: 'se1', series_id: 's1', number: 1, monitored: true }],
  episodes: [1, 2, 3, 4].map((n) => ({ id: `e${n}`, series_id: 's1', season_id: 'se1', season: 1, number: n, monitored: n !== 3 })),
}

type Call = { method: string; path: string; body?: unknown }
type Answer = [status: number, body: unknown]
/** An answer, or one that a test sends later (see `held`). */
type Reply = Answer | Promise<Answer>
const json = ([status, body]: Answer) => new Response(JSON.stringify(body), { status })

/** An answer that moss does not send until the test calls `send`. A test holds the job's last poll with it, so a
    state in between stays on screen until the test has seen it. */
function held(answer: Answer) {
  let send!: () => void
  const reply = new Promise<Answer>((resolve) => { send = () => resolve(answer) })
  return { reply, send }
}
const isReply = (v: Reply | Reply[]): v is Reply => !Array.isArray(v) || typeof v[0] === 'number'

/** A fake moss: the signed-in user, the monitoring flags, and whatever each test adds by "METHOD path". */
function server(is_admin: boolean, routes: Record<string, Reply | Reply[]> = {}) {
  const calls: Call[] = []
  const queue = Object.fromEntries(Object.entries(routes).map(([k, v]) => [k, isReply(v) ? [v] : [...v]]))
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0]!
    const method = init?.method ?? 'GET'
    calls.push({ method, path, body: init?.body ? JSON.parse(String(init.body)) : undefined })
    if (path.endsWith('/auth/me')) return json([200, { id: 'u1', username: 'ada', display_name: 'Ada', is_admin }])
    if (path === '/api/v1/admin/series/s1/monitoring') return json([200, flags])
    const answers = queue[`${method} ${path}`]
    if (answers?.length) return json(await (answers.length > 1 ? answers.shift()! : answers[0]!))
    return json([404, { error: { code: 'not_found', message: 'no' } }])
  }))
  return { calls, posts: () => calls.filter((c) => c.method === 'POST') }
}

function mount(title: LoadedTitle) {
  const session: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={acquisitionClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter>
          <ToastProvider>
            <SessionContext.Provider value={session}>
              <PlayContext.Provider value={vi.fn()}>
                <LoungeContext.Provider value={null}><TitleDetail title={title} startCollapsed={false} /></LoungeContext.Provider>
              </PlayContext.Provider>
            </SessionContext.Provider>
          </ToastProvider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

const toastText = () => document.querySelector('.toast')?.textContent ?? ''
const job = (state: string, result?: unknown, extra: object = {}) => ({ id: 'j1', kind: 'title_search', state, progress: 0, result, ...extra })

beforeEach(() => {
  vi.stubGlobal('scrollTo', vi.fn())
  localStorage.setItem('kow.tip.slash', '1')
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  searchTiming.pollMs = 1
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

/** Opens More and chooses its search (Search Monitored or Search Movie), which asks first. */
async function chooseSearch(label: string) {
  fireEvent.click(await screen.findByRole('button', { name: 'More actions' }))
  const menu = await screen.findByRole('menu', { name: 'More actions' })
  fireEvent.click(await within(menu).findByRole('menuitem', { name: label }))
  return screen.findByRole('alertdialog', { name: label })
}

/* ---- Search Monitored and Search Movie ---- */

test('Search Monitored: the confirm shows the wanted count, then the job runs in a toast and ends with the result', async () => {
  const result = { wanted: 5, searched: 5, grabbed: 3, nothing_found: 2, failed: 0, searches: [] }
  const done = held([200, job('completed', result)])
  const moss = server(true, {
    'POST /api/v1/admin/series/s1/search': [202, { ...job('queued'), promoted: false }],
    'GET /api/v1/jobs/j1': [[200, job('running')], done.reply],
  })
  mount(series)
  const ask = await chooseSearch('Search Monitored')
  expect(ask).toHaveTextContent('Search for all the episodes that are monitored?')
  // Episode 2 only: 1 is held, 3 is not monitored, 4 has not aired.
  await waitFor(() => expect(ask).toHaveTextContent('1 episode is wanted.'))
  fireEvent.click(within(ask).getByRole('button', { name: 'Search' }))
  await waitFor(() => expect(toastText()).toBe('Searching for the monitored episodes…'))
  done.send()
  await waitFor(() => expect(toastText()).toBe('Search done: 3 grabbed, 2 with nothing found'))
  expect(moss.posts()).toEqual([{ method: 'POST', path: '/api/v1/admin/series/s1/search', body: undefined }])
  expect(moss.calls.filter((c) => c.path === '/api/v1/jobs/j1').length).toBe(2)
})

test('Search Movie: a search already running is said so, and the job result names the grab', async () => {
  const result = { wanted: 1, searched: 1, grabbed: 1, nothing_found: 0, failed: 0, searches: [{ kind: 'movie', id: 'm1', outcome: 'grabbed', release_title: 'Dune.2021.2160p' }] }
  const done = held([200, job('completed', result)])
  server(true, {
    'POST /api/v1/admin/movies/m1/search': [202, { ...job('running'), promoted: true }],
    'GET /api/v1/jobs/j1': done.reply,
  })
  mount(movie)
  const ask = await chooseSearch('Search Movie')
  expect(ask).toHaveTextContent('Search for this movie?')
  fireEvent.click(within(ask).getByRole('button', { name: 'Search' }))
  await waitFor(() => expect(toastText()).toBe('A search for this title is already running. Waiting for it to end…'))
  done.send()
  await waitFor(() => expect(toastText()).toBe('Search done: grabbed Dune.2021.2160p'))
})

test('a failed job toasts its error', async () => {
  server(true, {
    'POST /api/v1/admin/movies/m1/search': [202, { ...job('queued'), promoted: false }],
    'GET /api/v1/jobs/j1': [200, job('failed', undefined, { error: 'no indexer answered' })],
  })
  mount(movie)
  fireEvent.click(within(await chooseSearch('Search Movie')).getByRole('button', { name: 'Search' }))
  await waitFor(() => expect(toastText()).toBe('The search failed: no indexer answered'))
})

test('no quality profile: the search says to add one', async () => {
  server(true, { 'POST /api/v1/admin/series/s1/search': [409, { error: { code: 'no_profile', message: 'the series has no quality profile' } }] })
  mount(series)
  fireEvent.click(within(await chooseSearch('Search Monitored')).getByRole('button', { name: 'Search' }))
  await waitFor(() => expect(toastText()).toBe('Add a quality profile first.'))
})

/* ---- an episode's Search ---- */

const openRowMenu = async (title: string) => {
  fireEvent.click(await screen.findByRole('button', { name: `Actions for ${title}` }))
  return screen.findByRole('menu', { name: `Actions for ${title}` })
}

test.each([
  ['nothing_accepted', { outcome: 'nothing_accepted', reasons: [{ code: 'quality_not_allowed', text: 'Quality not wanted', count: 6 }, { code: 'blocklisted', text: 'Blocklisted', count: 2 }], releases_found: 8, indexers_asked: 2 }, 'Nothing accepted: Quality not wanted (6), Blocklisted (2)'],
  ['no_results', { outcome: 'no_results', reasons: [], releases_found: 0, indexers_asked: 2 }, 'No releases found'],
])('Search on an episode not held that grabs nothing: %s', async (_, answer, said) => {
  const moss = server(true, { 'POST /api/v1/admin/episodes/e2/search': [200, answer] })
  mount(series)
  const menu = await openRowMenu('Second')
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Search' }))
  await waitFor(() => expect(toastText()).toBe(said))
  expect(moss.posts()).toEqual([{ method: 'POST', path: '/api/v1/admin/episodes/e2/search', body: undefined }])
})

test('Search on an episode not held: the row says Searching while moss searches; a grab shows no toast', async () => {
  let answer!: (r: Response) => void
  const moss = server(true)
  const base = vi.mocked(fetch).getMockImplementation()!
  vi.mocked(fetch).mockImplementation(async (url, init) => {
    if (String(url).startsWith('/api/v1/admin/episodes/e2/search')) {
      moss.calls.push({ method: 'POST', path: '/api/v1/admin/episodes/e2/search', body: undefined })
      return new Promise<Response>((resolve) => { answer = resolve })
    }
    return base(url as string, init)
  })
  mount(series)
  const menu = await openRowMenu('Second')
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Search' }))
  const row = document.querySelector('[data-ep="1-2"]')!
  expect(await within(row as HTMLElement).findByRole('status')).toHaveTextContent('Searching')
  expect(toastText()).toBeFalsy()
  answer(json([200, { outcome: 'grabbed', grab: { release_title: 'Ashfall.S01E02.1080p' }, reasons: [], releases_found: 4, indexers_asked: 2 }]))
  await waitFor(() => expect(within(row as HTMLElement).queryByRole('status')).not.toBeInTheDocument())
  expect(toastText()).toBeFalsy()
})

test('an owned episode has both searches in its menu, above Details and Download', async () => {
  server(true)
  mount(series)
  const menu = await openRowMenu('Pilot')
  const labels = within(menu).getAllByRole('menuitem').map((m) => m.textContent?.trim())
  const at = labels.indexOf('Search')
  expect(labels.slice(at, at + 2)).toEqual(['Search', 'Manual Search…'])
  expect(labels.indexOf('Details…')).toBeGreaterThan(at + 1)
})

test('a film has its searches at the top of More: Search Movie, then Manual Search', async () => {
  server(true)
  mount(movie)
  fireEvent.click(await screen.findByRole('button', { name: 'More actions' }))
  const menu = await screen.findByRole('menu', { name: 'More actions' })
  await within(menu).findByRole('menuitem', { name: 'Search Movie' })
  const labels = within(menu).getAllByRole('menuitem').map((m) => m.textContent?.trim())
  expect(labels.slice(0, 2)).toEqual(['Search Movie', 'Manual Search…'])
  expect(labels).not.toContain('Search')
})

const phoneWidth = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))

test('phone: a film\u2019s More menu has one automatic search (Search Movie), then Manual Search', async () => {
  phoneWidth()
  server(true)
  mount(movie)
  fireEvent.click(await screen.findByRole('button', { name: 'More' }))
  const menu = await screen.findByRole('menu', { name: 'More actions' })
  const labels = within(menu).getAllByRole('menuitem').map((m) => m.textContent?.trim())
  expect(labels.filter((l) => /Search/.test(l ?? ''))).toEqual(['Search Movie', 'Manual Search…'])
  expect(labels).not.toContain('Search')
})

test('phone: the episode sheet\u2019s Search shows Searching… until moss answers, then the toast says the result', async () => {
  phoneWidth()
  let answer!: (r: Response) => void
  const moss = server(true)
  const base = vi.mocked(fetch).getMockImplementation()!
  vi.mocked(fetch).mockImplementation(async (url, init) => {
    if (String(url).startsWith('/api/v1/admin/episodes/e2/search')) {
      moss.calls.push({ method: 'POST', path: '/api/v1/admin/episodes/e2/search', body: undefined })
      return new Promise<Response>((resolve) => { answer = resolve })
    }
    return base(url as string, init)
  })
  mount(series)
  fireEvent.click(await screen.findByRole('button', { name: /Second/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E2' })
  fireEvent.click(within(sheet).getByRole('button', { name: 'Search' }))
  const busy = await within(sheet).findByRole('button', { name: 'Searching' })
  expect(busy).toBeDisabled()
  fireEvent.click(busy)
  expect(moss.posts()).toHaveLength(1)
  answer(json([200, { outcome: 'no_results', reasons: [], releases_found: 0, indexers_asked: 2 }]))
  await waitFor(() => expect(toastText()).toBe('No releases found'))
  expect(within(sheet).getByRole('button', { name: 'Search' })).toBeEnabled()
})

test('a viewer sees no search anywhere: no title searches, no episode searches, no film searches', async () => {
  server(false)
  mount(series)
  const menu = await openRowMenu('Pilot')
  expect(within(menu).queryByRole('menuitem', { name: /Search/ })).toBeNull()
  // An episode not held has no menu at all.
  expect(screen.queryByRole('button', { name: 'Actions for Second' })).toBeNull()
  fireEvent.keyDown(menu, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('menu')).toBeNull())
  fireEvent.click(screen.getByRole('button', { name: 'More actions' }))
  const seriesMore = await screen.findByRole('menu', { name: 'More actions' })
  expect(within(seriesMore).queryByRole('menuitem', { name: /Search/ })).toBeNull()
  cleanup()
  server(false)
  mount(movie)
  fireEvent.click(await screen.findByRole('button', { name: 'More actions' }))
  const more = await screen.findByRole('menu', { name: 'More actions' })
  expect(within(more).queryByRole('menuitem', { name: /Search/ })).toBeNull()
})

/* ---- Manual Search ---- */

const release = (over: Partial<FoundRelease>): FoundRelease => ({
  indexer_id: 'i1', indexer_name: 'Alpha', protocol: 'torrent', title: 'Release', guid: 'g', download_url: 'https://alpha/dl', magnet_url: null, info_url: null,
  published: null, age_minutes: null, size: 1e9, grabs: null, seeders: 10, peers: 12, info_hash: 'abc', categories: [], flags: [],
  quality: 'webdl-1080p', score: 0, accepted: true, rank: 1, rejections: [], languages: [], custom_formats: [], ...over,
})
const found: ReleaseSearchResult = {
  indexers_asked: 2, indexers_cached: [],
  releases: [
    release({ guid: 'a', title: 'Ashfall.S01E02.1080p.WEB', size: 2e9, rank: 1, languages: ['German', 'English'], score: 5, custom_formats: [{ name: 'Repack', score: 10 }, { name: 'Bad group', score: -5 }] }),
    release({ guid: 'b', title: 'Ashfall.S01E02.720p.HDTV', size: 8e8, rank: 2, languages: ['French'], indexer_id: 'i2', indexer_name: 'Beta', protocol: 'usenet', download_url: 'https://beta/nzb', info_hash: null, seeders: null, peers: null }),
    release({ guid: 'c', title: 'Ashfall.S01E02.CAM', size: 5e9, accepted: false, rank: null, rejections: [{ code: 'quality_not_allowed', text: 'Quality not wanted' }] }),
  ],
  indexer_errors: [{ indexer_id: 'i3', indexer_name: 'Gamma', code: 'connect', message: 'timed out' }],
  indexers_skipped: [],
}
const target: GrabTarget = { kind: 'episode', library_id: 'l1', title: 'Ashfall', year: 2024, tvdb_id: 81189, season: 1, episodes: [{ number: 2, title: 'Second' }] }

function mountModal(load: (refresh: boolean) => Promise<ReleaseSearchResult> = vi.fn(async () => found)) {
  render(
    <QueryClientProvider client={acquisitionClient({ defaultOptions: { queries: { retry: false } } })}>
      <ToastProvider>
        <ReleaseSearch what="Ashfall · S1 E2" queryKey={['episode', 'e2']} load={load} target={target} onClose={vi.fn()} />
      </ToastProvider>
    </QueryClientProvider>,
  )
}
const titles = () => screen.getAllByRole('row').slice(1).map((r) => within(r).getAllByRole('cell')[2]!.textContent)

test("Manual Search: moss's order first, every column sorts both ways, and the filter keeps the accepted releases", async () => {
  server(true)
  mountModal()
  await screen.findByRole('table')
  expect(titles()).toEqual(['Ashfall.S01E02.1080p.WEB', 'Ashfall.S01E02.720p.HDTV', 'Ashfall.S01E02.CAM'])
  expect(screen.getByText(/Gamma/).closest('li')).toHaveTextContent('Gamma failed: timed out')
  const size = screen.getByRole('button', { name: 'Size' })
  fireEvent.click(size)
  expect(size.closest('th')).toHaveAttribute('aria-sort', 'ascending')
  expect(titles()).toEqual(['Ashfall.S01E02.720p.HDTV', 'Ashfall.S01E02.1080p.WEB', 'Ashfall.S01E02.CAM'])
  fireEvent.click(size)
  expect(size.closest('th')).toHaveAttribute('aria-sort', 'descending')
  expect(titles()).toEqual(['Ashfall.S01E02.CAM', 'Ashfall.S01E02.1080p.WEB', 'Ashfall.S01E02.720p.HDTV'])
  expect(screen.getByRole('button', { name: 'Release' }).closest('th')).not.toHaveAttribute('aria-sort')
  // Peers: a usenet release has none, and goes last.
  fireEvent.click(screen.getByRole('button', { name: 'Peers' }))
  expect(titles().at(-1)).toBe('Ashfall.S01E02.720p.HDTV')

  fireEvent.click(screen.getByRole('radio', { name: 'Accepted only' }))
  await waitFor(() => expect(titles()).toHaveLength(2))
  expect(titles()).not.toContain('Ashfall.S01E02.CAM')
})

test('Manual Search: the Languages column lists the languages of each release and sorts by them', async () => {
  server(true)
  mountModal()
  await screen.findByRole('table')
  const languages = () => screen.getAllByRole('row').slice(1).map((r) => within(r).getAllByRole('cell')[4]!.textContent)
  expect(languages()).toEqual(['German, English', 'French', '—'])
  const column = screen.getByRole('button', { name: 'Languages' })
  fireEvent.click(column)
  expect(column.closest('th')).toHaveAttribute('aria-sort', 'ascending')
  expect(languages()).toEqual(['French', 'German, English', '—'])
  fireEvent.click(column)
  // A release with no languages goes last both ways.
  expect(languages()).toEqual(['German, English', 'French', '—'])
})

test('Manual Search: the score opens the matched custom formats with their scores', async () => {
  server(true)
  mountModal()
  await screen.findByRole('table')
  const score = screen.getByRole('button', { name: 'Score +5: 2 custom formats' })
  // The button opens its popover natively (popovertarget); jsdom does not show it, so the list is read as hidden.
  const pop = document.getElementById(score.getAttribute('popovertarget')!)!
  expect(within(pop).getAllByRole('listitem', { hidden: true }).map((li) => li.textContent)).toEqual(['Repack+10', 'Bad group-5'])
  const none = screen.getAllByRole('button', { name: 'Score 0: 0 custom formats' })[0]!
  expect(document.getElementById(none.getAttribute('popovertarget')!)).toHaveTextContent('No custom formats')
})

test('Manual Search: an accepted release grabs at once, with the target, and its row shows it is grabbed', async () => {
  const moss = server(true, { 'POST /api/v1/admin/grabs': [201, { id: 'gr1', release_title: 'Ashfall.S01E02.1080p.WEB', client_name: 'qBittorrent' }] })
  mountModal()
  fireEvent.click(await screen.findByRole('button', { name: 'Grab Ashfall.S01E02.1080p.WEB' }))
  await screen.findByRole('button', { name: 'Grabbed Ashfall.S01E02.1080p.WEB' })
  expect(screen.getByRole('button', { name: 'Grabbed Ashfall.S01E02.1080p.WEB' })).toBeDisabled()
  expect(moss.posts()).toEqual([{ method: 'POST', path: '/api/v1/admin/grabs', body: {
    indexer_id: 'i1', title: 'Ashfall.S01E02.1080p.WEB', guid: 'a', protocol: 'torrent', download_url: 'https://alpha/dl', info_hash: 'abc', size: 2e9, quality: 'webdl-1080p',
    custom_formats: [{ name: 'Repack', score: 10 }, { name: 'Bad group', score: -5 }], languages: ['German', 'English'], target,
  } }])
  await waitFor(() => expect(toastText()).toBe('Sent Ashfall.S01E02.1080p.WEB to qBittorrent'))
})

test('Manual Search: a refused release asks "Grab anyway?" with its reasons, then grabs', async () => {
  const moss = server(true, { 'POST /api/v1/admin/grabs': [201, { id: 'gr2', release_title: 'Ashfall.S01E02.CAM', client_name: 'qBittorrent' }] })
  mountModal()
  fireEvent.click(await screen.findByRole('button', { name: 'Grab Ashfall.S01E02.CAM' }))
  const ask = await screen.findByRole('alertdialog', { name: 'Grab anyway?' })
  expect(ask).toHaveTextContent('Quality not wanted')
  expect(moss.posts()).toEqual([])
  fireEvent.click(within(ask).getByRole('button', { name: 'Grab' }))
  await screen.findByRole('button', { name: 'Grabbed Ashfall.S01E02.CAM' })
  expect(moss.posts()[0]?.body).toMatchObject({ guid: 'c', title: 'Ashfall.S01E02.CAM', target })
})

test('Manual Search: a refused address and an unreadable key are shown in plain words', async () => {
  server(true)
  mountModal(vi.fn(async () => ({
    ...found,
    indexer_errors: [{ indexer_id: 'i3', indexer_name: 'Gamma', code: 'address_refused' as const, message: 'refused 10.0.0.5' }],
    indexers_skipped: [{ indexer_id: 'i4', indexer_name: 'Delta', reason: 'secret_unreadable' as const, message: 'raw', until: null }],
  })))
  const list = await screen.findByRole('list', { name: 'Indexer problems' })
  expect(list).toHaveTextContent("Gamma failed: This indexer's address now points to your own network, so kownip stopped using it. Open the indexer and test it to allow it again.")
  expect(list).toHaveTextContent("Delta was skipped: The saved key can't be read. Enter it again.")
  expect(list).not.toHaveTextContent('10.0.0.5')
})

test('Manual Search: no releases, and a failed search with Try again', async () => {
  server(true)
  mountModal(vi.fn(async () => ({ ...found, releases: [], indexer_errors: [] })))
  expect(await screen.findByText('No releases found.')).toBeInTheDocument()
  cleanup()
  const load = vi.fn<(refresh: boolean) => Promise<ReleaseSearchResult>>().mockRejectedValueOnce(new Error('boom')).mockResolvedValue(found)
  mountModal(load)
  const alert = await screen.findByRole('alert')
  expect(alert).toHaveTextContent('The search failed.')
  fireEvent.click(within(alert).getByRole('button', { name: 'Try again' }))
  await screen.findByRole('table')
  // Try again skips the cache, as Search again does.
  expect(load.mock.calls).toEqual([[false], [true]])
})

test('Search again asks moss with refresh true and keeps the old rows while it runs', async () => {
  let answer!: (r: ReleaseSearchResult) => void
  const moss = server(true, { 'POST /api/v1/admin/episodes/e2/release-search': [200, found] })
  mount(series)
  fireEvent.click(within(await openRowMenu('Second')).getByRole('menuitem', { name: 'Manual Search…' }))
  const dialog = await screen.findByRole('dialog', { name: 'Manual Search' })
  await within(dialog).findByRole('table')
  // The second search waits, so its loading state can be seen.
  vi.mocked(fetch).mockImplementationOnce(() => new Promise((done) => { answer = (r) => done(new Response(JSON.stringify(r), { status: 200 })) }))
  fireEvent.click(within(dialog).getByRole('button', { name: 'Search again' }))
  const busy = await within(dialog).findByRole('button', { name: 'Searching…' })
  expect(busy).toBeDisabled()
  expect(within(dialog).getByRole('table')).toBeInTheDocument()
  answer(found)
  await within(dialog).findByRole('button', { name: 'Search again' })
  const searches = moss.posts().filter((c) => c.path === '/api/v1/admin/episodes/e2/release-search')
  expect(searches[0]?.body).toBeUndefined()
  expect(vi.mocked(fetch).mock.calls.at(-1)?.[1]?.body).toBe(JSON.stringify({ refresh: true }))
})

test('Manual Search: a cached answer says how old it is, from the oldest fetch', async () => {
  server(true)
  const ago = (min: number) => new Date(Date.now() - min * 60_000).toISOString()
  mountModal(vi.fn(async () => ({ ...found, indexers_cached: [
    { indexer_id: 'i1', indexer_name: 'Alpha', fetched_at: ago(5) },
    { indexer_id: 'i2', indexer_name: 'Beta', fetched_at: ago(25) },
  ] })))
  expect(await screen.findByText('Cached results from 25 min ago')).toBeInTheDocument()
  cleanup()
  mountModal()
  await screen.findByRole('table')
  expect(screen.queryByText(/Cached results/)).toBeNull()
})

test('Manual Search from an episode menu asks moss for that episode', async () => {
  const moss = server(true, { 'POST /api/v1/admin/episodes/e2/release-search': [200, found] })
  mount(series)
  fireEvent.click(within(await openRowMenu('Second')).getByRole('menuitem', { name: 'Manual Search…' }))
  const dialog = await screen.findByRole('dialog', { name: 'Manual Search' })
  await within(dialog).findByRole('table')
  expect(moss.posts()).toEqual([{ method: 'POST', path: '/api/v1/admin/episodes/e2/release-search', body: undefined }])
})

test('Manual Search is a modal on a wide screen and a bottom sheet with a grab bar at phone width, the name and Search again in its body', async () => {
  server(true)
  mountModal()
  const wide = (await screen.findByRole('dialog', { name: 'Manual Search' })).querySelector('.drawer')!
  expect(wide).toHaveClass('drawer-modal')
  expect(wide.querySelector('.drawer-head')).toHaveTextContent('Search again')
  cleanup()

  phoneWidth()
  server(true)
  mountModal()
  const sheet = (await screen.findByRole('dialog', { name: 'Manual Search' })).querySelector('.drawer')!
  expect(sheet).toHaveClass('drawer-bottom')
  expect(sheet).not.toHaveClass('drawer-modal')
  expect(sheet.querySelector('.drawer-grab')).toBeTruthy()
  expect(sheet.querySelector('.drawer-head')).not.toHaveTextContent('Search again')
  const head = sheet.querySelector('.drawer-body .rs-head') as HTMLElement
  expect(head).toHaveTextContent('Ashfall · S1 E2')
  expect(within(head).getByRole('button', { name: 'Search again' })).toBeTruthy()
  await screen.findByRole('table')
  expect(sheet.querySelector('.rs-scroll .rs-grab-col')).toBeTruthy()
})
