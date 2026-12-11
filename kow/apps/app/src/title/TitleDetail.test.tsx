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
import { episodeMenu } from './detail/EpisodeRow'
import { type LoadedTitle, loadEpisode, loadSeason, loadSeriesEpisodes, loadSeriesProgress } from '../queries/titleCalls'
import { resetWarmed } from '../fast-start/warm'
import { acquisitionClient } from '../testAcquisition'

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

const noRetry = { defaultOptions: { queries: { retry: false } } }
function mount(title: LoadedTitle, lounge: Lounge | null, play: PlayFn = vi.fn(), { startCollapsed = false, path = '/', acquisition = true } = {}) {
  const session: LoungeSession = { entered: lounge ? { id: 'r1' } : null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={acquisition ? acquisitionClient(noRetry) : new QueryClient(noRetry)}>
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

test('not in a room: Play, and no Lounge action on the title page', () => {
  const play = vi.fn<PlayFn>()
  mount(movie, null, play)
  expect(screen.queryByRole('button', { name: 'Start a Lounge Room' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'm1' }))
})

test('the host of a room with no title: the primary button is a plain Play and sends set_item', () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: null, file_id: null, phase: 'idle' })
  mount(movie, l, play)
  expect(screen.queryByRole('button', { name: 'Start a Lounge Room' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(l.send).toHaveBeenCalledWith({ t: 'set_item', item_id: 'm1' })
  expect(play).not.toHaveBeenCalled()
})

test("on the room's title the host's primary button is a plain Play and opens the player", () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 'm1' })
  mount(movie, l, play)
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'm1' }))
  expect(l.send).not.toHaveBeenCalled()
})

test('a member who is not the host: normal Play on their own, no Lounge button', () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: 'm9', host: 'u2' })
  mount(movie, l, play)
  expect(screen.queryByRole('button', { name: /^Start a Lounge Room$/ })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /^Play/ }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'm1' }))
  expect(l.send).not.toHaveBeenCalled()
})

test('a series: the host sends the hero episode, and an episode row sends its own id', async () => {
  const play = vi.fn<PlayFn>()
  const l = inRoom({ item_id: null, file_id: null, phase: 'idle' })
  mount(series, l, play)
  const main = await screen.findByRole('button', { name: /^Play S1/ })
  fireEvent.click(main)
  expect(l.send).toHaveBeenLastCalledWith({ t: 'set_item', item_id: 'e1' })
  fireEvent.click(await screen.findByRole('button', { name: 'Play Second' }))
  expect(l.send).toHaveBeenLastCalledWith({ t: 'set_item', item_id: 'e2' })
  expect(play).not.toHaveBeenCalled()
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

test('an administrator finds the title actions at the top of the hero More menu, for a film and a series', async () => {
  signedInAs(true)
  mount(movie, null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  let menu = await openDesktopMore()
  await waitFor(() => expect(itemLabels(menu).slice(0, 7)).toEqual(['Search Movie', 'Manual Search…', 'Manage Files', 'History', 'Monitoring', 'Edit', 'Delete']))
  expect(screen.queryByRole('button', { name: 'Title actions' })).toBeNull()
  cleanup()
  mount(series, null)
  menu = await openDesktopMore()
  await waitFor(() => expect(itemLabels(menu).slice(0, 6)).toEqual(['Search Monitored', 'Manage Episodes', 'History', 'Series Monitoring', 'Edit', 'Delete']))
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Search Monitored' }))
  expect(await screen.findByRole('alertdialog', { name: 'Search Monitored' })).toHaveTextContent('Search for all the episodes that are monitored?')
})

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

test('a viewer gets no title actions in More', async () => {
  signedInAs(false)
  mount(movie, null)
  await screen.findByRole('button', { name: /^Play/ })
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  const menu = await openDesktopMore()
  expect(itemLabels(menu)).not.toContain('Manage Files')
  expect(itemLabels(menu)).not.toContain('Search Movie')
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

test('phone: no hero; a header, then the season chips and the episodes in one list', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  expect(document.querySelector('.hero')).toBeNull()
  expect(screen.getByRole('banner', { name: 'Ashfall' })).toHaveClass('td-ph')
  const list = await screen.findByRole('region', { name: 'Episodes' })
  expect(list.querySelector('.td-chips')).not.toBeNull()
  await waitFor(() => expect(list.querySelectorAll('.td-pep')).toHaveLength(2))
  expect(list.querySelector('.td-ep')).toBeNull()
})

test('a collapsed start from an episode link opens at the top on a wide screen', () => {
  mount(series, null, vi.fn(), { startCollapsed: true, path: '/?episode=e2' })
  expect(window.scrollTo).toHaveBeenCalledWith(0, 0)
})

test('phone: a collapsed start from an episode link still reveals the episode, not the top', () => {
  phoneWidth()
  mount(series, null, vi.fn(), { startCollapsed: true, path: '/?episode=e2' })
  expect(window.scrollTo).not.toHaveBeenCalledWith(0, 0)
})

test('phone: a season chip swaps the episodes in place', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await screen.findByRole('button', { name: /Pilot/ })
  fireEvent.click(screen.getByRole('button', { name: /^Season 2\b/ }))
  await screen.findByRole('button', { name: /Return/ })
  expect(screen.queryByRole('button', { name: /Pilot/ })).toBeNull()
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

test('phone: a row opens the episode sheet; Play plays that episode and closes it; Close closes it', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  const play = vi.fn<PlayFn>()
  mount(twoSeasons, null, play)
  fireEvent.click(await screen.findByRole('button', { name: /Pilot/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E1' })
  expect(sheet).toHaveTextContent('Pilot')
  // No header row: the round X floats over the still, which runs to the top edge.
  expect(sheet.querySelector('.drawer-head--float button')).toHaveAccessibleName('Close')
  expect(sheet.querySelector('.td-sheet-hero .td-sheet-still')).not.toBeNull()
  expect(sheet).toHaveTextContent('It starts.')
  fireEvent.click(within(sheet).getByRole('button', { name: 'Play' }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: 'e1', startMs: 0 }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'S1 · E1' })).toBeNull())

  fireEvent.click(screen.getByRole('button', { name: /Second/ }))
  const again = await screen.findByRole('dialog', { name: 'S1 · E2' })
  fireEvent.click(within(again).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'S1 · E2' })).toBeNull())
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

test('phone: the episode sheet offers every action of the wide screen episode menu', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: /Pilot/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E1' })
  // Every action except Details: the sheet shows the details itself.
  const expected = episodeMenu({ watched: false, playFromStart: vi.fn(), toggleWatched: vi.fn(), onDetails: vi.fn(), download: vi.fn() })
    .flatMap((entry) => (entry !== 'separator' && 'label' in entry && entry.label !== 'Details…' ? [entry.label] : []))
  expect(expected.length).toBe(3)
  const subtitles = within(sheet).getByRole('button', { name: /^Subtitles/ })
  expect(subtitles).toHaveClass('la-act') // the same round action as Watched
  expect(within(sheet).getByRole('button', { name: 'Mark watched' })).toHaveClass('la-act')
  // Every icon action has a short label under it.
  const acts = sheet.querySelectorAll('.la-act')
  expect(acts.length).toBe(3)
  for (const act of acts) expect(act.querySelector('.la-label')?.textContent?.trim()).toBeTruthy()
  expect(within(sheet).getByRole('button', { name: 'Play' })).toBeInTheDocument()
  // Watched is a round action; the rest are behind More.
  fireEvent.click(within(sheet).getByRole('button', { name: 'More' }))
  const menu = await screen.findByRole('menu', { name: 'More for this episode' })
  for (const label of expected) {
    const inSheet = within(sheet).queryByRole('button', { name: label })
    const inMenu = within(menu).queryByRole('menuitem', { name: new RegExp(`^${label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`) })
    expect(inSheet ?? inMenu, label).not.toBeNull()
  }
})

test('phone: the title header has the Play row, then labelled round actions in one row, and no empty More', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  const row = await screen.findByRole('group', { name: 'Title actions' })
  const acts = row.querySelectorAll('.la-act')
  expect(acts.length).toBeGreaterThanOrEqual(1)
  for (const act of acts) expect(act.querySelector('.la-label')?.textContent?.trim(), act.getAttribute('aria-label') ?? '').toBeTruthy()
  expect(within(row).queryByRole('button', { name: 'My list' })).toBeNull()
  expect(within(row).queryByRole('button', { name: 'More' })).toBeNull()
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

test('phone: neither the header nor the episode sheet has a Lounge action', async () => {
  phoneWidth()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  expect(screen.queryByRole('button', { name: /Lounge/ })).toBeNull()
  fireEvent.click(await screen.findByRole('button', { name: /Pilot/ }))
  const sheet = await screen.findByRole('dialog', { name: 'S1 · E1' })
  expect(within(sheet).queryByRole('button', { name: /Lounge/ })).toBeNull()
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

test('wide: the season details read the season route when they open, and again for the next season', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  let answer!: (s: typeof seasonOne) => void
  vi.mocked(loadSeason).mockImplementation((_id, number) => (number === 1 ? new Promise((r) => { answer = r }) : Promise.resolve({ ...seasonOne, id: 'se2', number: 2, cast: [], crew: [] })) as never)
  mount(twoSeasons, null)
  await screen.findByRole('button', { name: 'Details for Pilot' })
  expect(loadSeason).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'About Season 1' }))
  const panel = await screen.findByRole('dialog', { name: 'Ashfall · Season 1' })
  expect(loadSeason).toHaveBeenCalledWith('s1', 1)
  expect(within(panel).getByLabelText('Loading season details')).toHaveAttribute('aria-busy', 'true')
  answer(seasonOne)
  await waitFor(() => expect(within(panel).getByText('Directed by').nextElementSibling).toHaveTextContent('Dee Rector'))
  expect(within(within(panel).getByRole('region', { name: 'Cast' })).getByText('Sia Season')).toBeInTheDocument()
  fireEvent.click(within(panel).getByRole('button', { name: 'Next season' }))
  const next = await screen.findByRole('dialog', { name: 'Ashfall · Season 2' })
  expect(loadSeason).toHaveBeenCalledWith('s1', 2)
  await waitFor(() => expect(within(next).getByText('No cast or crew is known for this season.')).toBeInTheDocument())
})

test('wide: a season only the guide lists (404) shows the series credits', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  vi.mocked(loadSeason).mockResolvedValue(null)
  const withCast = { kind: 'series', series: { ...(twoSeasons as { series: object }).series, cast: [credit('Sam Series', { character: 'Hero', order: 0 })], crew: [] } } as unknown as LoadedTitle
  mount(withCast, null)
  fireEvent.click(await screen.findByRole('button', { name: 'About Season 1' }))
  const panel = await screen.findByRole('dialog', { name: 'Ashfall · Season 1' })
  expect(await within(panel).findByText('Sam Series')).toBeInTheDocument()
  expect(within(panel).queryByRole('alert')).toBeNull()
})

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

test('without acquisition a series page lists only the seasons and episodes that the server holds', async () => {
  signedInAs(false)
  vi.mocked(loadSeriesEpisodes).mockResolvedValue({
    seasons: [
      { number: 1, title: 'Season 1', episode_count: 4, available_count: 2 },
      { number: 2, title: 'Season 2', episode_count: 8, available_count: 0 },
    ],
    items: [
      ...guide.items.filter((e) => e.season_number === 1),
      { id: 'e9', series_id: 's1', season_number: 1, number: 9, title: 'Lost', availability: 'missing', files: [] },
      { series_id: 's1', season_number: 1, number: 10, title: 'Later', air_date: '2099-01-01', availability: 'unaired', files: [] },
      { series_id: 's1', season_number: 2, number: 1, title: 'Return', availability: 'missing', files: [] },
    ],
  } as never)
  const held = { ...series, series: { ...(series as { series: object }).series, seasons: [{ id: 'se1', number: 1, available_count: 2 }, { id: 'se2', number: 2, available_count: 0 }] } } as unknown as LoadedTitle
  mount(held, null, undefined, { acquisition: false })
  expect(await screen.findByRole('button', { name: 'Play Second' })).toBeInTheDocument()
  expect(screen.getByText('2 episodes')).toBeInTheDocument()
  expect(screen.getByText('1 season')).toBeInTheDocument()
  for (const name of ['Lost', 'Later', 'Not downloaded', 'Season 2']) expect(screen.queryByText(name)).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'About Season 1' }))
  const panel = await screen.findByRole('dialog', { name: 'Ashfall · Season 1' })
  expect(panel).toHaveTextContent('2 episodes')
  expect(panel).not.toHaveTextContent(/downloaded/)
})

test('wide: the episode menu opens the details too', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'Actions for Second' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: /^Details/ }))
  expect(await screen.findByRole('dialog', { name: 'S1 · E2 · Second' })).toBeInTheDocument()
})

/* ---- monitoring on the title page (administrators): dimmed rows, no toggles ---- */

type Call = { method: string; path: string; body: unknown }
/** moss for the monitoring tests: who is signed in, the series' flags, and the two PATCH routes (which can fail). */
function monitoringServer({ is_admin = true, fail = false, series = true } = {}) {
  const calls: Call[] = []
  let flags = {
    id: 's1', monitored: series,
    seasons: [{ id: 'se1', series_id: 's1', number: 1, monitored: true }, { id: 'se2', series_id: 's1', number: 2, monitored: false }],
    episodes: [
      { id: 'e1', series_id: 's1', season_id: 'se1', season: 1, number: 1, monitored: true },
      { id: 'e2', series_id: 's1', season_id: 'se1', season: 1, number: 2, monitored: false },
      { id: 'e3', series_id: 's1', season_id: 'se2', season: 2, number: 1, monitored: true },
    ],
  }
  const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status })
  vi.stubGlobal('fetch', vi.fn(async (url: string, init?: RequestInit) => {
    const path = String(url).split('?')[0]!
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) as { monitored: boolean } : undefined
    calls.push({ method, path, body })
    if (path.endsWith('/auth/me')) return json(200, { id: 'u1', username: 'ada', display_name: 'Ada', is_admin })
    if (path === '/api/v1/admin/series/s1/monitoring') return json(200, flags)
    const season = path.match(/^\/api\/v1\/admin\/seasons\/(\w+)$/)?.[1]
    const episode = path.match(/^\/api\/v1\/admin\/episodes\/(\w+)$/)?.[1]
    if ((season || episode) && method === 'PATCH') {
      if (fail) return json(500, { error: { code: 'internal', message: 'boom' } })
      if (season) {
        flags = { ...flags, seasons: flags.seasons.map((s) => (s.id === season ? { ...s, monitored: body!.monitored } : s)) }
        return json(200, flags.seasons.find((s) => s.id === season))
      }
      flags = { ...flags, episodes: flags.episodes.map((e) => (e.id === episode ? { ...e, monitored: body!.monitored } : e)) }
      return json(200, flags.episodes.find((e) => e.id === episode))
    }
    return json(404, { error: { code: 'not_found', message: 'no' } })
  }))
  return { calls, patches: () => calls.filter((c) => c.method === 'PATCH'), gets: () => calls.filter((c) => c.path === '/api/v1/admin/series/s1/monitoring') }
}

const ROW: Record<string, string> = { Pilot: 'e1', Second: 'e2' }
const rowOf = (title: string) => document.querySelector(`[data-ep="${ROW[title]}"]`)!
/** The name of a monitoring toggle, and not of the Monitoring action in More. */
const TOGGLE = /^Monitor (episode|season|specials)/

test('monitoring: an administrator sees no monitor toggles on the title page; an unmonitored episode is dimmed', async () => {
  monitoringServer()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await waitFor(() => expect(rowOf('Second')).toHaveClass('is-unmonitored'))
  expect(rowOf('Pilot')).not.toHaveClass('is-unmonitored')
  expect(screen.queryByRole('button', { name: TOGGLE })).toBeNull()
  expect(document.querySelector('.td-mon, .td-chip-mon')).toBeNull()
})

test('monitoring: an unmonitored series dims every row', async () => {
  monitoringServer({ series: false })
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await waitFor(() => expect(rowOf('Pilot')).toHaveClass('is-unmonitored'))
  expect(rowOf('Second')).toHaveClass('is-unmonitored')
})

test('monitoring: phone rows are dimmed and have no toggle', async () => {
  phoneWidth()
  monitoringServer()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await waitFor(() => expect(rowOf('Second')).toHaveClass('is-unmonitored'))
  expect(screen.queryByRole('button', { name: TOGGLE })).toBeNull()
})

test('monitoring: a viewer sees no toggles and nothing is asked of the admin routes', async () => {
  const server = monitoringServer({ is_admin: false })
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await screen.findByRole('button', { name: 'Play Pilot' })
  await waitFor(() => expect(server.calls.some((c) => c.path.endsWith('/auth/me'))).toBe(true))
  expect(screen.queryByRole('button', { name: TOGGLE })).toBeNull()
  expect(document.querySelector('.is-unmonitored')).toBeNull()
  expect(server.gets()).toHaveLength(0)
})

test('monitoring: a film gets no toggles', async () => {
  const server = monitoringServer()
  mount(movie, null)
  await waitFor(() => expect(server.calls.some((c) => c.path.endsWith('/auth/me'))).toBe(true))
  expect(itemLabels(await openDesktopMore())).toContain('Monitoring')
  expect(screen.queryByRole('button', { name: TOGGLE })).toBeNull()
})

test('without acquisition a title has no search and no monitoring, and moss is asked for nothing about its downloads', async () => {
  const server = monitoringServer()
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(movie, null, undefined, { acquisition: false })
  await waitFor(() => expect(server.calls.some((c) => c.path.endsWith('/auth/me'))).toBe(true))
  let menu = await openDesktopMore()
  await waitFor(() => expect(itemLabels(menu).slice(0, 4)).toEqual(['Manage Files', 'History', 'Edit', 'Delete']))
  for (const name of ['Search Movie', 'Manual Search…', 'Monitoring']) expect(itemLabels(menu)).not.toContain(name)
  expect(menu.firstElementChild).not.toHaveAttribute('role', 'separator')
  expect(within(menu).queryByRole('menuitemcheckbox', { name: 'Download overview' })).toBeNull()
  cleanup()
  mount(twoSeasons, null, undefined, { acquisition: false })
  await screen.findByRole('button', { name: 'Play Pilot' })
  menu = await openDesktopMore()
  await waitFor(() => expect(itemLabels(menu)).toEqual(['Manage Episodes', 'History', 'Edit', 'Delete']))
  // The series has no general items without acquisition, so no divider closes the menu.
  expect(menu.firstElementChild).not.toHaveAttribute('role', 'separator')
  expect(menu.lastElementChild).not.toHaveAttribute('role', 'separator')
  expect(document.querySelector('.is-unmonitored')).toBeNull()
  expect(server.calls.map((c) => c.path).filter((path) => /acquisition|fast-start|warm|monitoring|wanted/.test(path))).toEqual([])
})

/* ---- the title actions in the phone's More menu ---- */

const openMore = async () => {
  fireEvent.click(within(screen.getByRole('group', { name: 'Title actions' })).getByRole('button', { name: 'More' }))
  return screen.findByRole('menu', { name: 'More actions' })
}
const menuLabels = (menu: HTMLElement) => within(menu).getAllByRole('menuitem').map((item) => item.textContent?.trim())

test('phone: an administrator finds the title actions at the top of More, in their groups, then the general items', async () => {
  phoneWidth()
  signedInAs(true)
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  let menu = await openMore()
  await waitFor(() => expect(menuLabels(menu)).toEqual(['Search Monitored', 'Manage Episodes', 'History', 'Series Monitoring', 'Edit', 'Delete']))
  expect(menu.querySelectorAll('[role="separator"]').length).toBeGreaterThanOrEqual(3)
  // A click opens the same dialog as on the desktop.
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'History' }))
  const history = await screen.findByRole('dialog', { name: 'History' })
  expect(history.querySelector('.drawer')).toHaveClass('drawer-bottom')
  fireEvent.click(within(history.querySelector<HTMLElement>('.drawer-foot')!).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'History' })).toBeNull())
  menu = await openMore()
  fireEvent.click(within(menu).getByRole('menuitem', { name: 'Search Monitored' }))
  expect(await screen.findByRole('alertdialog', { name: 'Search Monitored' })).toHaveTextContent('Search for all the episodes that are monitored?')
})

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

test('phone: a viewer gets no title actions in More', async () => {
  phoneWidth()
  signedInAs(false)
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  await waitFor(() => expect(fetch).toHaveBeenCalled())
  const menu = await openMore()
  expect(within(menu).getAllByRole('menuitemcheckbox').map((item) => item.textContent?.trim())).toEqual(['Download overview'])
  expect(within(menu).queryAllByRole('menuitem')).toEqual([])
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

test('download: a film asks moss for the link of its file and saves it through an anchor', async () => {
  phoneWidth()
  const { posts, clicks } = downloadServer()
  mount(movie, null)
  fireEvent.click(within(await openMore()).getByRole('menuitem', { name: 'Download' }))
  await waitFor(() => expect(clicks).toHaveLength(1))
  expect(posts).toEqual(['/api/v1/files/f1/download'])
  expect(clicks[0]).toEqual({ href: '/video/tok/original/Dune.mkv', download: 'Dune (2021).mkv' })
  expect(document.querySelector('a[download]')).toBeNull()
})

test("download: an episode row's menu saves that episode's file", async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  const { posts, clicks } = downloadServer()
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'Actions for Pilot' }))
  fireEvent.click(await screen.findByRole('menuitem', { name: 'Download' }))
  await waitFor(() => expect(clicks).toHaveLength(1))
  expect(posts).toEqual(['/api/v1/files/fe1/download'])
})

test('download: an episode with no file has no Download action', async () => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  mount(twoSeasons, null)
  fireEvent.click(await screen.findByRole('button', { name: 'Actions for Second' }))
  await screen.findByRole('menuitem', { name: /^Details/ })
  expect(screen.queryByRole('menuitem', { name: 'Download' })).toBeNull()
})

test('download: a refusal shows an error toast and saves nothing', async () => {
  phoneWidth()
  const { posts, clicks } = downloadServer({ fail: true })
  mount(movie, null)
  fireEvent.click(within(await openMore()).getByRole('menuitem', { name: 'Download' }))
  expect(await screen.findByText(/The file is gone/)).toBeInTheDocument()
  expect(posts).toEqual(['/api/v1/files/f1/download'])
  expect(clicks).toHaveLength(0)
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

test('opening a title warms it once per page session', async () => {
  const warms = stubFastStart({ hover: false, title_open: true })
  mount(movie, null)
  await waitFor(() => expect(warms).toEqual(['POST /api/v1/items/m1/warm?reason=title_open']))
  cleanup()
  mount(movie, null)
  await screen.findByRole('button', { name: /^Play/ })
  await new Promise((resolve) => setTimeout(resolve, 50))
  expect(warms).toHaveLength(1)
})

test('a series warms by its own id: moss picks the episode', async () => {
  const warms = stubFastStart({ hover: false, title_open: true })
  mount(series, null)
  await waitFor(() => expect(warms).toEqual(['POST /api/v1/items/s1/warm?reason=title_open']))
})

test('with title open off, opening a title does not warm', async () => {
  const warms = stubFastStart({ hover: true, title_open: false })
  mount(movie, null)
  await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([url]) => String(url).endsWith('/api/v1/fast-start'))).toBe(true))
  await new Promise((resolve) => setTimeout(resolve, 50))
  expect(warms).toEqual([])
})

test('the breadcrumb library name links to the library page', async () => {
  mount(movie, null)
  const link = await screen.findByRole('link', { name: 'Films' })
  expect(link.getAttribute('href')).toBe('/library/l1')
})

test('the collapsed header shows the library link before the year', async () => {
  mount(series, null, vi.fn(), { startCollapsed: true })
  const link = await screen.findByRole('link', { name: 'Films' })
  expect(link.getAttribute('href')).toBe('/library/l1')
  expect(link.closest('.td-facts')?.textContent).toMatch(/^Films/)
})

test('the episode menu ends with Details and Download, below the searches', () => {
  const entries = episodeMenu({ watched: false, playFromStart: vi.fn(), toggleWatched: vi.fn(), onDetails: vi.fn(), download: vi.fn(),
    searches: [{ label: 'Search', onSelect: vi.fn() }, { label: 'Manual Search…', onSelect: vi.fn() }] })
  expect(entries.map((e) => (e === 'separator' ? '—' : 'label' in e ? e.label : '?'))).toEqual(
    ['Play from beginning', 'Mark watched', '—', 'Search', 'Manual Search…', '—', 'Details…', 'Download'])
})

/** jsdom has no layout: the width of a row's actions is a function of how many labels are folded away. */
function widenActionsBy(rowWidth: number, widths: number[]) {
  const fold = (el: HTMLElement) => Number(el.dataset.fold ?? 0)
  const scroll = vi.spyOn(HTMLElement.prototype, 'scrollWidth', 'get').mockImplementation(function (this: HTMLElement) { return this.classList.contains('td-acts') ? widths[fold(this)]! : 0 })
  const client = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(function (this: HTMLElement) { return this.classList.contains('td-acts') ? rowWidth : 0 })
  onTestFinished(() => { scroll.mockRestore(); client.mockRestore() })
}

test.each([
  ['fits as it is', 500, '0'],
  ['folds Details first', 450, '1'],
  ['then Subtitles', 380, '2'],
  ['then Play', 320, '3'],
  ['stops at the last fold when nothing fits', 100, '3'],
])('wide: a selected episode row %s', async (_name, rowWidth, fold) => {
  vi.mocked(loadSeriesEpisodes).mockResolvedValue(guide as never)
  widenActionsBy(rowWidth, [480, 430, 360, 300])
  mount(twoSeasons, null)
  await waitFor(() => expect(document.querySelector('.td-ep.is-sel .td-acts')).toHaveAttribute('data-fold', fold))
})
