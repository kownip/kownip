import { afterEach, beforeEach, expect, onTestFinished, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { PlayContext, type PlayFn } from '../player/context'
import { SessionContext, type LoungeSession } from '../lounge/session'
import { LoungeContext, type Lounge } from '../lounge/useLounge'
import { expectWire, makeLounge, makeMember, makeRoom } from '../lounge/testing'
import { TitleDetail } from './TitleDetail'
import { type LoadedTitle, loadEpisode, loadSeason, loadSeriesEpisodes, loadSeriesProgress } from '../queries/titleCalls'
import { resetWarmed } from '../fast-start/warm'

vi.mock('../queries/titleCalls', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../queries/titleCalls')>()),
  loadSeriesEpisodes: vi.fn(async () => ({
    seasons: [{ number: 1, title: 'Season 1', episode_count: 1, available_count: 1 }],
    items: [
      { id: 'e1', series_id: 's1', season_number: 1, number: 1, title: 'Pilot', availability: 'available', playable: true, files: [] },
      { id: 'e2', series_id: 's1', season_number: 1, number: 2, title: 'Second', availability: 'available', playable: true, files: [] },
    ],
  })),
  loadSeriesProgress: vi.fn(async () => ({ items: [], next_episode_id: 'e1' })),
  loadContinue: vi.fn(async () => ({ items: [] })),
  loadLibrary: vi.fn(async () => ({ id: 'l1', name: 'Films' })),
  loadMore: vi.fn(async () => []),
  loadEpisode: vi.fn(async () => { throw new Error('not found') }),
  loadSeason: vi.fn(async () => null),
}))

beforeEach(() => {
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })))
  vi.stubGlobal('scrollTo', vi.fn())
  localStorage.setItem('kow.tip.slash', '1')
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); resetWarmed() })

const movie = { kind: 'movie', movie: { id: 'm1', library_id: 'l1', title: 'Dune', year: 2021, genres: [], runtime_s: 7000, files: [{ id: 'f1', playable: true, tracks: [] }], spoken_languages: [], production_companies: [], production_countries: [], keywords: [], ratings: [] } } as unknown as LoadedTitle
const series = { kind: 'series', series: { id: 's1', library_id: 'l1', title: 'Ashfall', year: 2024, genres: [], seasons: [{ id: 'se1', number: 1 }], ratings: [] } } as unknown as LoadedTitle

const sam = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
const inRoom = (room = {}, me = makeMember()) => makeLounge({ room: makeRoom(room), memberId: me.id, members: [me, sam], send: vi.fn(expectWire) })

function mount(title: LoadedTitle, lounge: Lounge | null, play: PlayFn = vi.fn(), { startCollapsed = false, path = '/' } = {}) {
  const session: LoungeSession = { entered: lounge ? { id: 'r1' } : null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={[path]}>
          <ToastProvider>
            <SessionContext.Provider value={session}>
              <PlayContext.Provider value={play}>
                <LoungeContext.Provider value={lounge}><TitleDetail title={title} startCollapsed={startCollapsed} /></LoungeContext.Provider>
              </PlayContext.Provider>
            </SessionContext.Provider>
          </ToastProvider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test("on the room's title the host's primary button is a plain Play and opens the player", () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 'm1' })
  mount(movie, l, play)
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'm1' }))
  expect(l.send).not.toHaveBeenCalled()
})

/* ---- the admin actions in More ---- */

const signedInAs = (is_admin: boolean) => vi.stubGlobal('fetch', vi.fn(async (url: string) => String(url).endsWith('/auth/me')
  ? new Response(JSON.stringify({ id: 'u1', username: 'ada', display_name: 'Ada', is_admin }), { status: 200 })
  : new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })))

/** Opens the More menu (the hero's, or the collapsed header's) and returns it. */
const openDesktopMore = async () => {
  fireEvent.click(await screen.findByRole('button', { name: 'More actions' }))
  return screen.findByRole('menu', { name: 'More actions' })
}
const itemLabels = (menu: HTMLElement) => within(menu).getAllByRole('menuitem').map((item) => item.textContent?.trim())

test('the collapsed header has a More menu on the right with the same entries as the hero', async () => {
  signedInAs(true)
  mount(series, null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  const hero = await openDesktopMore()
  await waitFor(() => expect(itemLabels(hero)).toContain('Delete'))
  const expected = itemLabels(hero)
  fireEvent.keyDown(hero, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('menu', { name: 'More actions' })).toBeNull())
  fireEvent.click(screen.getByRole('button', { name: 'Collapse hero' }))
  const header = await waitFor(() => { const el = document.querySelector<HTMLElement>('.td-hero-summary'); expect(el).not.toBeNull(); return el! })
  fireEvent.click(within(header).getByRole('button', { name: 'More actions' }))
  const menu = await screen.findByRole('menu', { name: 'More actions' })
  expect(itemLabels(menu)).toEqual(expected)
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'History' }))
  expect(await screen.findByRole('dialog', { name: 'History' })).toBeInTheDocument()
})

/* ---- phone width (760px and below) ---- */

const phoneWidth = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
const twoSeasons = { kind: 'series', series: { id: 's1', library_id: 'l1', title: 'Ashfall', year: 2024, genres: ['Drama'], seasons: [{ id: 'se1', number: 1 }, { id: 'se2', number: 2 }], ratings: [] } } as unknown as LoadedTitle
const guide = {
  seasons: [{ number: 1, title: 'Season 1', episode_count: 1, available_count: 1 }, { number: 2, title: 'Season 2', episode_count: 1, available_count: 1 }],
  items: [
    { id: 'e1', series_id: 's1', season_number: 1, number: 1, title: 'Pilot', overview: 'It starts.', air_date: '2024-01-02', runtime_s: 2700, availability: 'available', playable: true, files: [{ id: 'fe1', playable: true, tracks: [] }] },
    { id: 'e2', series_id: 's1', season_number: 1, number: 2, title: 'Second', availability: 'available', playable: true, files: [] },
    { id: 'e3', series_id: 's1', season_number: 2, number: 1, title: 'Return', availability: 'available', playable: true, files: [] },
  ],
}

test('a collapsed start from an episode link opens at the top on a wide screen', () => {
  mount(series, null, vi.fn(), { startCollapsed: true, path: '/?episode=e2' })
  expect(window.scrollTo).toHaveBeenCalledWith(0, 0)
})

test('phone: tapping the chosen season chip again opens the season details', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await screen.findByRole('button', { name: /Pilot/ })
  // A chip that is not chosen only chooses its season.
  fireEvent.click(screen.getByRole('button', { name: /^Season 2\b/ }))
  await screen.findByRole('button', { name: /Return/ })
  expect(screen.queryByRole('dialog')).toBeNull()
  // The chosen one opens its details.
  fireEvent.click(screen.getByRole('button', { name: /^Season 2\b/ }))
  expect(await screen.findByRole('dialog', { name: 'Ashfall · Season 2' })).toBeInTheDocument()
})

test('phone: in a room, the host plays an episode from the sheet through the room', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: null, file_id: null, phase: 'idle' })
  mount(twoSeasons, l, play)
  fireEvent.click(await screen.findByRole('button', { name: /Second/ }))
  fireEvent.click(within(await screen.findByRole('dialog', { name: 'S1 · E2' })).getByRole('button', { name: 'Play' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'set_item', item_id: 'e2' })
  expect(play).not.toHaveBeenCalled()
})

test('phone: a part watched episode shows its progress and time left once, inside Resume', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue({ ...guide, items: guide.items.map((e) => e.id === 'e1' ? { ...e, files: [{ id: 'f1', playable: true, tracks: [{ type: 'video', codec: 'h264', width: 3840, height: 2160 }, { type: 'audio', codec: 'aac', channels: 2, default: true }] }] } : e) } as never)
  vi.mocked(loadSeriesProgress).mockResolvedValueOnce({ items: [{ episode_id: 'e1', position_ms: 1_200_000, duration_ms: 2_700_000, watched: false }], next_episode_id: 'e1' } as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: /Pilot/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E1' })
  await waitFor(() => expect(within(sheet).getByRole('button', { name: 'Resume 25 min left' })).toBeInTheDocument())
  expect(sheet.textContent!.match(/left/g)).toHaveLength(1)
  expect(sheet.querySelectorAll('.td-prog')).toHaveLength(0) // no bar of its own: the one in Resume
  const bar = within(sheet).getByRole('button', { name: /^Resume/ }).querySelector<HTMLElement>('.la-bar > i')
  expect(bar?.style.width).toBe(`${(1_200_000 / 2_700_000) * 100}%`)
  expect(within(sheet).getByRole('button', { name: 'Play from beginning' })).toHaveClass('la-side') // beside Resume
  // The file's facts are in the sheet's File section, not behind More.
  expect(within(sheet).getByRole('region', { name: 'File' })).toHaveTextContent('h264')
  fireEvent.click(within(sheet).getByRole('button', { name: 'More' }))
  const menu = await screen.findByRole('menu', { name: 'More for this episode' })
  expect(within(menu).queryByRole('menuitem', { name: /Details|File info/ })).toBeNull()
})

/* ---- episode details ---- */

const credit = (name: string, extra: object) => ({ provider: 'tmdb', provider_id: name, credit_id: name, name, original_name: name, gender: 0, known_for_department: '', popularity: 0, profile_url: '', character: '', department: '', job: '', order: null, episode_count: 0, ...extra })
const fullPilot = {
  id: 'e1', title: 'Pilot', external_ids: { imdb: 'tt123' }, files: [],
  cast: [credit('Ana Lead', { character: 'Mara', order: 0 }), credit('Gus Guest', { character: 'Visitor', order: 500 })],
  crew: [credit('Dee Rector', { department: 'Directing', job: 'Director' }), credit('Wren Writer', { department: 'Writing', job: 'Writer' })],
}

test('wide: Details opens the panel with the credits; Next steps to the next episode; the row has no description toggle', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  vi.mocked(loadEpisode).mockImplementation(async (id) => (id === 'e1' ? fullPilot : { ...fullPilot, id, title: 'Second', cast: [], crew: [] }) as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'Details for Pilot' }))
  expect(screen.queryByRole('button', { name: /description/ })).toBeNull()
  const panel = await screen.findByRole('dialog', { name: 'S1 · E1 · Pilot' })
  expect(within(panel).getByText('It starts.')).toBeInTheDocument()
  await waitFor(() => expect(within(panel).getByText('Directed by').nextElementSibling).toHaveTextContent('Dee Rector'))
  expect(within(panel).getByText('Written by').nextElementSibling).toHaveTextContent('Wren Writer')
  expect(within(within(panel).getByRole('region', { name: 'Guest stars' })).getByText('Gus Guest')).toBeInTheDocument()
  expect(within(within(panel).getByRole('region', { name: 'Cast' })).getByText('Ana Lead')).toBeInTheDocument()
  expect(within(panel).getByRole('link', { name: 'IMDb' })).toHaveAttribute('href', 'https://www.imdb.com/title/tt123/')
  expect(within(panel).getByRole('button', { name: 'Previous episode' })).toBeDisabled()
  fireEvent.click(within(panel).getByRole('button', { name: 'Next episode' }))
  const next = await screen.findByRole('dialog', { name: 'S1 · E2 · Second' })
  await waitFor(() => expect(within(next).getByText('No cast or crew is known for this episode.')).toBeInTheDocument())
  expect(within(next).getByRole('button', { name: 'Next episode' })).toBeDisabled()
})

/* ---- season details ---- */

const seasonOne = { id: 'se1', series_id: 's1', number: 1, cast: [credit('Sia Season', { character: 'Lead', order: 0 })], crew: [credit('Dee Rector', { department: 'Directing', job: 'Director' })] }

test('wide: a season whose credits fail to load says so and keeps its links', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  vi.mocked(loadSeason).mockRejectedValue(new Error('server down'))
  const withTmdb = { kind: 'series', series: { ...(twoSeasons as { series: object }).series, external_ids: { tmdb: '42' } } } as unknown as LoadedTitle
  mount(withTmdb, null)
  fireEvent.click(await screen.findByRole('button', { name: 'About Season 1' }))
  const panel = await screen.findByRole('dialog', { name: 'Ashfall · Season 1' })
  expect(await within(panel).findByRole('alert')).toHaveTextContent('The cast and crew could not be loaded.')
  expect(within(panel).queryByText(/No cast or crew/)).toBeNull()
  expect(within(panel).getByRole('link', { name: /TMDB/ })).toHaveAttribute('href', 'https://www.themoviedb.org/tv/42/season/1')
})

test('wide: a failed reload of a season keeps the credits it has and shows no error', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  vi.mocked(loadSeason).mockReset().mockResolvedValueOnce(seasonOne as never).mockRejectedValue(new Error('server down'))
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'About Season 1' }))
  let panel = await screen.findByRole('dialog', { name: 'Ashfall · Season 1' })
  expect(await within(panel).findByText('Sia Season')).toBeInTheDocument()
  fireEvent.click(within(panel).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Ashfall · Season 1' })).toBeNull())
  // Opening it again reads the season again (the answer is old), and that read fails.
  fireEvent.click(screen.getByRole('button', { name: 'About Season 1' }))
  panel = await screen.findByRole('dialog', { name: 'Ashfall · Season 1' })
  await waitFor(() => expect(loadSeason).toHaveBeenCalledTimes(2))
  await act(async () => { await Promise.resolve() })
  expect(within(panel).getByText('Sia Season')).toBeInTheDocument()
  expect(within(panel).queryByRole('alert')).toBeNull()
})

test('wide: a missing episode fetches its full details, shows the air date and Not downloaded once in its row', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue({
    ...guide,
    items: [
      ...guide.items,
      { id: 'e9', series_id: 's1', season_number: 1, number: 9, title: 'Lost', overview: 'Gone.', air_date: '2024-02-03', runtime_s: 1800, availability: 'missing', playable: false, files: [] },
    ],
  } as never)
  vi.mocked(loadEpisode).mockImplementation(async (id) => ({ ...fullPilot, id, title: 'Lost', external_ids: { imdb: 'tt999' } }) as never)
  mount(twoSeasons, null)
  await screen.findByRole('button', { name: 'Details for Lost' })
  const row = document.querySelector<HTMLElement>('[data-ep="1-9"]')!
  fireEvent.click(row.querySelector('.td-pick')!)
  expect(within(row).getAllByText('Not downloaded')).toHaveLength(1)
  fireEvent.click(within(row).getByRole('button', { name: 'Details for Lost' }))
  const panel = await screen.findByRole('dialog', { name: 'S1 · E9 · Lost' })
  expect(loadEpisode).toHaveBeenCalledWith('e9')
  await waitFor(() => expect(within(panel).getByText('Directed by').nextElementSibling).toHaveTextContent('Dee Rector'))
  expect(within(within(panel).getByRole('region', { name: 'Guest stars' })).getByText('Gus Guest')).toBeInTheDocument()
  expect(within(panel).getByRole('link', { name: 'IMDb' })).toHaveAttribute('href', 'https://www.imdb.com/title/tt999/')
  expect(panel.querySelector('.td-hero-meta')).toHaveTextContent(/2024.*· 30 min · Not downloaded|Feb.*Not downloaded/)
  expect(within(panel).queryByRole('button', { name: /Mark watched|Play/ })).toBeNull()
})



/* ---- the title actions in the phone's More menu ---- */

const openMore = async () => {
  fireEvent.click(within(screen.getByRole('group', { name: 'Title actions' })).getByRole('button', { name: 'More' }))
  return screen.findByRole('menu', { name: 'More actions' })
}
const menuLabels = (menu: HTMLElement) => within(menu).getAllByRole('menuitem').map((item) => item.textContent?.trim())

test('phone: a film gets the film actions in More', async () => {
  phoneWidth()
  signedInAs(true)
  mount(movie, null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  const menu = await openMore()
  await waitFor(() => expect(menuLabels(menu).slice(0, 7)).toEqual(['Search Movie', 'Manual Search…', 'Manage Files', 'History', 'Monitoring', 'Edit', 'Delete']))
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Search Movie' }))
  expect(await screen.findByRole('alertdialog', { name: 'Search Movie' })).toHaveTextContent('Search for this movie?')
})

/* ---- Download: moss signs a link to the file, and an anchor click saves it ---- */

/** moss for the download tests: POST /files/{id}/download answers a link, or 404 with `fail`. Returns the paths posted. */
function downloadServer({ fail = false } = {}) {
  const posts: string[] = []
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0]!
    if (init?.method === 'POST' && path.startsWith('/api/v1/files/')) {
      posts.push(path)
      return fail
        ? new Response(JSON.stringify({ error: { code: 'not_found', message: 'The file is gone.' } }), { status: 404 })
        : new Response(JSON.stringify({ url: '/video/tok/original/Dune.mkv', file_name: 'Dune (2021).mkv', size: 42 }), { status: 200 })
    }
    return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })
  }))
  const clicks: { href: string | null; download: string }[] = []
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (this: HTMLAnchorElement) { clicks.push({ href: this.getAttribute('href'), download: this.download }) })
  onTestFinished(() => click.mockRestore())
  return { posts, clicks }
}

test("download: an episode row's menu saves that episode's file", async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  const { posts, clicks } = downloadServer()
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'Actions for Pilot' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Download' }))
  await waitFor(() => expect(clicks).toHaveLength(1))
  expect(posts).toEqual(['/api/v1/files/fe1/download'])
})

/** Answers `GET /fast-start` with `flags` and a warm with 202; anything else is 404. Returns the warm calls. */
function stubFastStart(flags: { hover: boolean; title_open: boolean }) {
  const warms: string[] = []
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url)
    if (path.endsWith('/api/v1/fast-start')) return new Response(JSON.stringify({ ...flags, hover_dwell_ms: 500 }), { status: 200 })
    if (path.includes('/warm?')) { warms.push(`${init?.method} ${path}`); return new Response(null, { status: 202 }) }
    return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })
  }))
  return warms
}

test('a series warms by its own id: moss picks the episode', async () => {
  const warms = stubFastStart({ hover: false, title_open: true })
  mount(series, null)
  await waitFor(() => expect(warms).toEqual(['POST /api/v1/items/s1/warm?reason=title_open']))
})

test('wide: a click on an episode brings the chips and the list to its resting place; a focus does not', async () => {
  const scrolled: Element[] = []
  Element.prototype.scrollIntoView = function () { scrolled.push(this) }
  onTestFinished(() => { delete (Element.prototype as Partial<Element>).scrollIntoView })
  const episode = (n: number) => ({ id: `e${n}`, series_id: 's1', season_number: 1, number: n, title: `Part ${n}`, availability: 'available', playable: true, files: [] })
  vi.mocked(loadSeriesEpisodes).mockResolvedValue({ seasons: [{ number: 1, title: 'Season 1', episode_count: 3, available_count: 3 }], items: [1, 2, 3].map(episode) } as never)
  mount(series, null)
  const title = await screen.findByRole('button', { name: 'Part 3' })
  const list = title.closest<HTMLElement>('.td-scroll')!
  const before = list.querySelector<HTMLElement>('[data-ep="e2"]')!
  // jsdom has no layout. The second row moves up while the first one, which was open, closes.
  let top = 400
  Object.defineProperty(before, 'offsetTop', { get: () => top })
  Object.defineProperty(list, 'scrollHeight', { value: 1000 })
  Object.defineProperty(list, 'clientHeight', { value: 300 })

  act(() => title.focus())
  await act(() => new Promise((done) => setTimeout(done, 100)))
  expect(list.scrollTop).toBe(0)
  expect(scrolled).toEqual([])

  fireEvent.click(title)
  expect(scrolled).toEqual([document.querySelector('.td-lhead')])
  await waitFor(() => expect(list.scrollTop).toBeGreaterThan(50))
  top = 100
  // The second row rests 12px below the top of the list.
  await waitFor(() => expect(Math.abs(list.scrollTop - 88)).toBeLessThan(1), { timeout: 2000 })
})
