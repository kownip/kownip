import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
import { AuthProvider, createQueryClient, installInputModality } from '@kow/shared'
import { AppRoutes } from '../App'
import { deleteTitleNow } from '../title/dropTitle'
import { rememberCardFocus } from '../title/transition'
import { PlayerProvider } from '../player/PlayerHost'
import { seriesAnswer, seriesFixtureAnswer } from '../title/seriesFixture'
import { resetWarmed } from '../fast-start/warm'

let uninstallModality: () => void
beforeEach(() => {
  localStorage.setItem('kow.tip.slash', '1') // the first-search tip has its own test
  uninstallModality = installInputModality() // main.tsx installs it in the app
})

afterEach(() => {
  uninstallModality()
  cleanup()
  vi.unstubAllGlobals()
  resetWarmed()
  fastStart = FAST_START_OFF
  gone.clear()
  for (const key of Object.keys(localStorage)) if (key.startsWith('kow.home.')) localStorage.removeItem(key)
  rowGate = undefined
  libraries = FILMS
  noTitles = false
  justAdded = undefined
  asAdmin = false
  rowDelay = 0
  heroGate = undefined
})

/** Whether `home()` signs in an admin (who also gets admin hits in Search). */
let asAdmin = false
/** The answer to a DELETE, and the query client and fetched paths of the last `home()`. */
let deleteAnswer: Promise<Response> = Promise.resolve(new Response(null, { status: 204 }))
let lastClient: QueryClient
const fetched: string[] = []
/** Titles moss has deleted: its lists leave them out (e1 is an episode of t1). */
const gone = new Set<string>()
/** While set, moss does not answer for the libraries, the collections and the rows. */
let rowGate: Promise<void> | undefined
/** The libraries moss lists. */
const FILMS = [{ id: 'l1', name: 'Films' }] as object[]
let libraries: object[] | 'error' = FILMS
/** Whether moss has no titles: its rows and Continue watching are empty. */
let noTitles = false
/** While set, the titles of Just added, with nothing to resume. */
let justAdded: object[] | undefined
/** How long moss takes to answer each of those, in ms. */
let rowDelay = 0
/** While set, moss does not answer for the series Ashfall Tapes (the hero's detail). */
let heroGate: Promise<void> | undefined
/** The answer to `GET /fast-start`. */
const FAST_START_OFF = { hover: false, title_open: false, hover_dwell_ms: 500 }
let fastStart = FAST_START_OFF

/** moss's answer to starting playback of a file it remuxes, with no subtitle and no skip segments. */
const PLAYBACK = {
  processing: { video: 'remux', audio: 'remux' }, mode: 'remux', url: '/video/f1/index.m3u8', expires_at: '2099-01-01T00:00:00Z', file_id: 'f1',
  protocol: 'hls', packager: 'mpegts', tracks: { video: 1, audio: 1, subtitle: 0 }, subtitle: null, unavailable: [], resume_position_ms: null, next_episode: null, segments: [],
}

function Where() {
  const { pathname, search } = useLocation()
  return <output data-testid="where">{pathname + search}</output>
}

/** Home, signed in, with a probe that prints the current route. */
async function home(withPlayer = false, continueGate?: Promise<void>, backdrop = false, initialBackdrop = false, withCanvas = false, laterCardGate?: Promise<void>, withLogo = false, withSeries = false) {
  const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200 })
  const added = { kind: 'movie', id: 't1', library_id: 'l1', title: 'Ashfall Tapes', year: 2021, genres: ['Drama'], poster_url: '/api/v1/images/t1', playable: true, added_at: '2026-11-01T00:00:00Z' }
  fetched.length = 0
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    const path = String(url)
    fetched.push(`${init?.method ?? 'GET'} ${path}`)
    if (init?.method === 'DELETE') return deleteAnswer
    if (justAdded && path.includes('/api/v1/rows/just_added')) return json({ items: justAdded, has_more: false })
    if (justAdded && path.includes('/api/v1/continue-watching')) return json({ items: [] })
    if (noTitles && /\/api\/v1\/(continue-watching|collections|rows|libraries\/)/.test(path)) return json({ items: [], has_more: false })
    if (path.includes('/api/v1/fast-start')) return json(fastStart)
    if (path.includes('/warm?')) return new Response(null, { status: 202 })
    // Continue watching: an episode of Ashfall Tapes (S2 E4) and the movie Saltmarsh.
    if (path.includes('/api/v1/continue-watching')) { await continueGate; return json({ items: [
      { item_id: 'e1', kind: 'episode', series_id: 't1', season_number: 2, episode_number: 4, title: 'Ashfall Tapes', year: 2024, library_id: 'l1', genres: ['Drama'], poster_url: '/api/v1/images/t1', tagline: 'Play it back.', overview: 'A box of tapes turns up in the ash.', ...(initialBackdrop ? { backdrop_url: '/api/v1/images/initial' } : {}), position_ms: 600_000, duration_ms: 2_400_000, updated_at: '2026-11-04T00:00:00Z', next_episode: null, next_missing: null },
      { item_id: 't2', kind: 'movie', series_id: null, season_number: null, episode_number: null, title: 'Saltmarsh', year: 2023, library_id: 'l1', genres: ['Thriller'], poster_url: '/api/v1/images/t2', ...(backdrop ? { backdrop_url: '/api/v1/images/backdrop' } : {}), ...(withLogo ? { logo_url: '/api/v1/images/logo' } : {}), position_ms: 1_000_000, duration_ms: 6_800_000, updated_at: '2026-11-03T00:00:00Z', next_episode: null, next_missing: null },
    ].filter((entry) => !gone.has(entry.item_id === 'e1' ? 't1' : entry.item_id)) }) }
    if (path.includes('/api/v1/movies/e1')) return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no such movie' } }), { status: 404 })
    if (path.includes('/api/v1/movies/t2')) { await laterCardGate; return json({ id: 't2', library_id: 'l1', title: 'Saltmarsh', year: 2023, genres: ['Thriller'], overview: 'A long synopsis.', ratings: [], files: [], keywords: [], production_companies: [], production_countries: [], spoken_languages: [], poster_url: '/api/v1/images/t2', ...(backdrop ? { backdrop_url: '/api/v1/images/backdrop' } : {}), ...(withLogo ? { logo_url: '/api/v1/images/logo' } : {}) }) }
    if (path.includes('/api/v1/episodes/e1')) return json({ id: 'e1', series_id: 't1', season_id: 't1-s2', number: 4, files: [] })
    if (path.endsWith('/api/v1/series/t1')) { await heroGate; return json(seriesAnswer({ overview: 'A box of tapes turns up in the ash.', genres: ['Drama'], ...(initialBackdrop ? { backdrop_url: '/api/v1/images/initial' } : {}) })) }
    if (path.includes('/acquisition')) return json({ items: [] })
    const fixture = seriesFixtureAnswer(path)
    if (fixture) return fixture
    if (/\/api\/v1\/(libraries|collections|rows)/.test(path)) { await rowGate; if (rowDelay) await new Promise((resolve) => setTimeout(resolve, rowDelay)) }
    if (path.includes('/api/v1/libraries/l1/titles')) return json({ items: gone.has('t1') ? [] : [added], has_more: false })
    if (path.includes('/api/v1/libraries')) return libraries === 'error' ? new Response('{}', { status: 500 }) : json({ items: libraries })
    if (path.includes('/api/v1/collections')) return json({ items: [{ id: 'c1', library_id: 'l1', name: 'Slow-burn mysteries', item_count: 2 }] })
    if (path.includes('/api/v1/rows/just_added')) return json({ items: [...(gone.has('t1') ? [] : [added]), ...(withSeries ? [{ ...added, kind: 'series', id: 'series1', title: 'A series with a poster' }] : [])], has_more: false })
    if (path.includes('/api/v1/rows/')) return json({ items: [], has_more: false })
    if (path.includes('/api/v1/search/areas')) return json({ items: [{ area: 'playback', keys: [{ id: 'user.settings.playback.audio_language', key: 'audio_language', label: 'Default audio language', scope: 'user' }] }] })
    if (path.includes('/api/v1/search/online')) return json({ items: [], providers: [] })
    if (path.includes('/api/v1/search?')) return json({ items: [], next_cursor: null })
    if (path.includes('/api/v1/admin/search?')) return json({ items: [{ kind: 'job', id: 'j1', title: 'Scan · Films', subtitle: 'Job · completed', matched: 'name' }] })
    if (path.endsWith('/api/v1/auth/me')) return json({ id: 'u2', username: 'bo', display_name: 'Bo', is_admin: asAdmin })
    if (init?.method === 'POST' && /\/api\/v1\/items\/[^/]+\/playback$/.test(path)) return json(PLAYBACK)
    return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no such path' } }), { status: 404 })
  }))
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  lastClient = client
  const container = withCanvas ? document.body.appendChild(Object.assign(document.createElement('main'), { className: 'canvas' })) : undefined
  render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/']}>
          {withPlayer ? <PlayerProvider><AppRoutes /><Where /></PlayerProvider> : <><AppRoutes /><Where /></>}
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
    { container },
  )
  return (name: string) => within(screen.getByRole('heading', { name }).closest('section')!)
}

const where = () => screen.getByTestId('where').textContent

test('mouse movement clears the keyboard-focused Home item', async () => {
  const shelf = await home()
  const card = await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))
  fireEvent.keyDown(document.body, { key: 'ArrowDown' })
  card.focus()
  expect(card).toHaveFocus()
  const now = vi.spyOn(Date, 'now')
  try {
    for (const [time, x] of [[0, 0], [100, 1], [200, 2], [300, 3]]) {
      now.mockReturnValue(time!)
      const event = new MouseEvent('pointermove', { bubbles: true, clientX: x })
      Object.defineProperty(event, 'pointerType', { value: 'mouse' })
      document.body.dispatchEvent(event)
    }
    expect(card).not.toHaveFocus()
    expect(document.documentElement).not.toHaveAttribute('data-input-mode')
  } finally { now.mockRestore() }
})

test('waits for Continue watching before choosing the initial hero', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => { release = resolve })
  const shelf = await home(false, gate)
  await waitFor(() => expect(shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })).toBeInTheDocument())
  expect(screen.queryByRole('region', { name: /Resume|Featured/ })).not.toBeInTheDocument()
  release()
  expect(await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })).toBeInTheDocument()
})

test('a card asks moss for a picture sized to its width', async () => {
  const shelf = await home()
  await screen.findByRole('heading', { name: 'Continue watching' })
  const card = await shelf('Continue watching').findByRole('button', { name: /^Ashfall Tapes/ })
  const image = card.querySelector<HTMLImageElement>('.hm-image')!
  expect(image.getAttribute('src')).toMatch(/[?&]w=(320|640)$/)
  expect(image.getAttribute('srcset')).toContain('w=1920 1920w')
  expect(image.getAttribute('sizes')).toMatch(/^\d+(\.\d+)?px$/)
})

test('reveals Home artwork when it loads and falls back if it fails', async () => {
  const shelf = await home()
  await screen.findByRole('heading', { name: 'Continue watching' })
  const card = await shelf('Continue watching').findByRole('button', { name: /^Ashfall Tapes/ })
  const image = card.querySelector<HTMLImageElement>('.hm-image')!
  expect(image).not.toHaveAttribute('data-ready')
  expect(card.querySelector('.hm-image-loading')).toBeInTheDocument()
  fireEvent.load(image)
  expect(image).toHaveAttribute('data-ready', 'loaded')
  expect(card.querySelector('.hm-image-loading')).toBeInTheDocument() // fades out under the picture
  // jsdom has no AnimationEvent, so React listens for the prefixed name there.
  fireEvent(image, new Event('webkitAnimationEnd', { bubbles: true }))
  expect(image).toHaveAttribute('data-ready', 'shown')
  expect(card.querySelector('.hm-image-loading')).not.toBeInTheDocument()
  fireEvent.error(image)
  expect(card.querySelector('.hm-image')).not.toBeInTheDocument()
  expect(card.querySelector('.hm-ph')).toHaveTextContent('Ashfall Tapes')
})

test('with reduced motion a loaded picture is shown at once and its skeleton goes', async () => {
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: /reduce|min-width/.test(query), media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} }))
  const shelf = await home()
  await screen.findByRole('heading', { name: 'Continue watching' })
  const card = await shelf('Continue watching').findByRole('button', { name: /^Ashfall Tapes/ })
  const image = card.querySelector<HTMLImageElement>('.hm-image')!
  fireEvent.load(image)
  expect(image).toHaveAttribute('data-ready', 'shown')
  expect(card.querySelector('.hm-image-loading')).not.toBeInTheDocument()
})

test('Home with no metadata looks finished, and fills in when the row is read again', async () => {
  const bare = (id: string, title: string) => ({ kind: 'movie', id, library_id: 'l1', title, genres: [], playable: true, added_at: '2026-11-01T00:00:00Z' })
  justAdded = [bare('b1', 'Look Back'), bare('b2', 'Saltmarsh')]
  const shelf = await home()
  const hero = await screen.findByRole('region', { name: 'Featured Look Back' })
  expect(hero.querySelector('.hero-meta')).toBeNull()
  const card = await waitFor(() => shelf('Just added').getByRole('button', { name: 'Saltmarsh' }))
  expect(card.querySelector('.hm-d')).toBeEmptyDOMElement()
  expect(card.querySelector('.hm-ph')).toHaveTextContent('Saltmarsh')
  expect(card.querySelector('.hm-image, .sk')).toBeNull()

  justAdded = [bare('b0', 'A new one'), justAdded[0]!, { ...justAdded[1], year: 2023, genres: ['Thriller'], poster_url: '/api/v1/images/b2' }]
  card.focus()
  await act(() => lastClient.invalidateQueries({ queryKey: ['row'] }))
  await waitFor(() => expect(card.querySelector('.hm-d')).toHaveTextContent('2023 · Thriller'))
  // The same card, in a row that grew at its front.
  expect(shelf('Just added').getByRole('button', { name: 'A new one' })).toBeInTheDocument()
  expect(card).toHaveFocus()
  // The placeholder stays under the picture until it has faded in.
  const image = card.querySelector('.hm-image')!
  expect(card.querySelector('.hm-ph')).toBeInTheDocument()
  expect(card.querySelector('.sk')).toBeNull()
  fireEvent.load(image)
  expect(card.querySelector('.hm-ph')).toBeInTheDocument()
  fireEvent(image, new Event('webkitAnimationEnd', { bubbles: true }))
  expect(card.querySelector('.hm-ph')).toBeNull()
})

test('a featured title with no poster gives way once to one that has it, with no loading hero between', async () => {
  const bare = (id: string, title: string, poster_url?: string) => ({ kind: 'movie', id, library_id: 'l1', title, genres: [], playable: true, poster_url, added_at: '2026-11-01T00:00:00Z' })
  justAdded = [bare('b1', 'Look Back'), bare('b2', 'Saltmarsh')]
  await home()
  await screen.findByRole('region', { name: 'Featured Look Back' })
  justAdded = [bare('b1', 'Look Back'), bare('b2', 'Saltmarsh', '/api/v1/images/b2')]
  let loading = false
  const watch = new MutationObserver(() => { loading ||= !!document.querySelector('.hero[aria-label="Loading"]') })
  watch.observe(document.body, { childList: true, subtree: true })
  await act(() => lastClient.invalidateQueries({ queryKey: ['row'] }))
  expect(await screen.findByRole('region', { name: 'Featured Saltmarsh' })).toBeInTheDocument()
  justAdded = [bare('b1', 'Look Back', '/api/v1/images/b1'), justAdded[1]!]
  await act(() => lastClient.invalidateQueries({ queryKey: ['row'] }))
  await act(() => new Promise((resolve) => setTimeout(resolve, 50)))
  expect(screen.getByRole('region', { name: 'Featured Saltmarsh' })).toBeInTheDocument()
  watch.disconnect()
  expect(loading).toBe(false)
})

test('a series poster has a play control even before its next episode is resolved', async () => {
  const shelf = await home(false, undefined, false, false, false, undefined, false, true)
  await screen.findByRole('heading', { name: 'Just added' })
  expect(await shelf('Just added').findByRole('button', { name: 'Play A series with a poster', hidden: true })).toBeInTheDocument()
})

test('the shelf end card uses the poster frame and links to its library', async () => {
  const shelf = await home()
  await screen.findByRole('heading', { name: 'Films' })
  const films = shelf('Films')
  const poster = await films.findByRole('button', { name: /^Ashfall Tapes/ })
  const browse = films.getByRole('link', { name: 'Browse all from Films' })
  expect(browse).toHaveAttribute('href', '/library/l1')
  expect(browse.querySelector('.poster-art')).toHaveAttribute('data-material', 'tile')

  poster.focus()
  fireEvent.keyDown(poster, { key: 'ArrowRight' })
  expect(browse).toHaveFocus()
  fireEvent.click(browse)
  expect(where()).toBe('/library/l1')
})

test('fetches a library shelf near the viewport, unloads it, and restores cached cards', async () => {
  const observers: Array<{ callback: IntersectionObserverCallback; targets: Set<Element> }> = []
  class Observer {
    callback: IntersectionObserverCallback
    targets = new Set<Element>()
    constructor(callback: IntersectionObserverCallback) { this.callback = callback; observers.push(this) }
    observe(target: Element) { this.targets.add(target) }
    disconnect() { this.targets.clear() }
    unobserve(target: Element) { this.targets.delete(target) }
  }
  vi.stubGlobal('IntersectionObserver', Observer)
  await home()
  const slot = await waitFor(() => {
    const el = document.querySelector('[data-row-key="library:l1"]')
    expect(el).toBeInTheDocument()
    return el!
  })
  const calls = () => vi.mocked(fetch).mock.calls.filter(([url]) => String(url).includes('/api/v1/libraries/l1/titles'))
  expect(calls()).toHaveLength(0)
  const intersect = (isIntersecting: boolean) => act(() => {
    for (const observer of observers) if (observer.targets.has(slot)) observer.callback([{ target: slot, isIntersecting } as IntersectionObserverEntry], observer as unknown as IntersectionObserver)
  })
  intersect(true)
  await within(slot as HTMLElement).findByRole('button', { name: /^Ashfall Tapes/ })
  expect(screen.getByRole('heading', { name: 'Films' })).toBeInTheDocument()
  await waitFor(() => expect(calls()).toHaveLength(1))
  intersect(false)
  expect(screen.queryByRole('heading', { name: 'Films' })).not.toBeInTheDocument()
  intersect(true)
  expect(screen.getByRole('heading', { name: 'Films' })).toBeInTheDocument()
  expect(calls()).toHaveLength(1)
})

test.each([
  [503, 3, 'a failed shelf stays usable and can be retried after its automatic attempts'],
  [404, 1, 'a shelf whose list is missing is asked for once'],
])('%i: %s', async (status, expectedAttempts) => {
  const observers: Array<{ callback: IntersectionObserverCallback; targets: Set<Element> }> = []
  class Observer {
    callback: IntersectionObserverCallback
    targets = new Set<Element>()
    constructor(callback: IntersectionObserverCallback) { this.callback = callback; observers.push(this) }
    observe(target: Element) { this.targets.add(target) }
    disconnect() { this.targets.clear() }
    unobserve(target: Element) { this.targets.delete(target) }
  }
  vi.stubGlobal('IntersectionObserver', Observer)
  await home()
  // The app's own retry policy, which the test client turns off.
  lastClient.setDefaultOptions({ queries: { retry: createQueryClient().getDefaultOptions().queries?.retry } })
  const slot = await waitFor(() => {
    const el = document.querySelector('[data-row-key="library:l1"]')
    expect(el).toBeInTheDocument()
    return el!
  })
  const original = vi.mocked(fetch).getMockImplementation()!
  let fail = true
  let attempts = 0
  vi.mocked(fetch).mockImplementation((...args) => {
    if (String(args[0]).includes('/api/v1/libraries/l1/titles')) {
      attempts++
      if (fail) return Promise.resolve(new Response('{}', { status }))
    }
    return original(...args)
  })
  act(() => {
    for (const observer of observers) if (observer.targets.has(slot)) observer.callback([{ target: slot, isIntersecting: true } as IntersectionObserverEntry], observer as unknown as IntersectionObserver)
  })
  expect(slot.querySelector('[aria-busy="true"]')).toBeInTheDocument()
  const retry = await within(slot as HTMLElement).findByRole('button', { name: 'Retry' }, { timeout: 10_000 })
  expect(attempts).toBe(expectedAttempts)
  fail = false
  fireEvent.click(retry)
  expect(await within(slot as HTMLElement).findByRole('button', { name: /^Ashfall Tapes/ })).toBeInTheDocument()
}, 12_000)

test('prioritizes Continue watching and hero requests over lower rows', async () => {
  await home()
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  const calls = vi.mocked(fetch).mock.calls
  const priority = (path: string) => calls.find(([url]) => String(url).includes(path))?.[1]?.priority
  expect(priority('/api/v1/continue-watching')).toBe('high')
  expect(priority('/api/v1/rows/just_added')).toBe('low')
})

test('changes the hero only after a sustained hover and cancels when the pointer leaves', async () => {
  const shelf = await home()
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  const card = (await shelf('Continue watching').findByRole('button', { name: /^Saltmarsh/ })).closest('.hm-card')!
  fireEvent.pointerEnter(card, { pointerType: 'mouse' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 150)))
  expect(screen.getByRole('region', { name: /Resume.*Ashfall Tapes/i })).toBeInTheDocument()
  fireEvent.pointerLeave(card, { pointerType: 'mouse' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 500)))
  expect(screen.getByRole('region', { name: /Resume.*Ashfall Tapes/i })).toBeInTheDocument()
  fireEvent.pointerEnter(card, { pointerType: 'mouse' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 150)))
  expect(screen.getByRole('region', { name: /Resume.*Ashfall Tapes/i })).toBeInTheDocument()
  expect(await screen.findByRole('region', { name: /Resume.*Saltmarsh/i })).toBeInTheDocument()
})

test('a pointer that rests on a card for the dwell warms it once', async () => {
  fastStart = { hover: true, title_open: true, hover_dwell_ms: 100 }
  const shelf = await home()
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  const card = (await shelf('Continue watching').findByRole('button', { name: /^Saltmarsh/ })).closest('.hm-card')!
  const warms = () => fetched.filter((call) => call.includes('/warm?'))
  await waitFor(() => expect(fetched.some((call) => call.includes('/api/v1/fast-start'))).toBe(true))
  await act(() => new Promise((resolve) => setTimeout(resolve, 0)))
  // The pointer leaves before the dwell: no warm.
  fireEvent.pointerEnter(card, { pointerType: 'mouse' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 50)))
  fireEvent.pointerLeave(card, { pointerType: 'mouse' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 150)))
  expect(warms()).toEqual([])
  // It stays: one warm.
  fireEvent.pointerEnter(card, { pointerType: 'mouse' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 150)))
  expect(warms()).toEqual(['POST /api/v1/items/t2/warm?reason=hover'])
  // The same card again: no second warm.
  fireEvent.pointerLeave(card, { pointerType: 'mouse' })
  fireEvent.pointerEnter(card, { pointerType: 'mouse' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 150)))
  expect(warms()).toHaveLength(1)
  // Keyboard focus does not warm.
  const other = await shelf('Continue watching').findByRole('button', { name: /^Ashfall Tapes/ })
  fireEvent.focus(other)
  await act(() => new Promise((resolve) => setTimeout(resolve, 150)))
  expect(warms()).toHaveLength(1)
})

test('with hover off, resting on a card does not warm', async () => {
  fastStart = { hover: false, title_open: true, hover_dwell_ms: 100 }
  const shelf = await home()
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  await waitFor(() => expect(fetched.some((call) => call.includes('/api/v1/fast-start'))).toBe(true))
  const card = (await shelf('Continue watching').findByRole('button', { name: /^Saltmarsh/ })).closest('.hm-card')!
  fireEvent.pointerEnter(card, { pointerType: 'mouse' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 200)))
  expect(fetched.filter((call) => call.includes('/warm?'))).toEqual([])
})

test('keyboard focus changes the hero without waiting for the hover dwell', async () => {
  const shelf = await home()
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  const card = await shelf('Continue watching').findByRole('button', { name: /^Saltmarsh/ })
  fireEvent.focus(card)
  expect(await screen.findByRole('region', { name: /Resume.*Saltmarsh/i }, { timeout: 400 })).toBeInTheDocument()
})

test('preloads first-row clear art and backdrops at low priority', async () => {
  const images: { src: string; priority: string }[] = []
  class PreloadedImage {
    onload: (() => void) | null = null
    onerror: (() => void) | null = null
    fetchPriority = ''
    set src(src: string) {
      images.push({ src, priority: this.fetchPriority })
      queueMicrotask(() => this.onload?.())
    }
  }
  vi.stubGlobal('Image', PreloadedImage)
  await home(false, undefined, true, false, false, undefined, true)
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  await waitFor(() => {
    expect(images).toEqual(expect.arrayContaining([
      expect.objectContaining({ src: expect.stringContaining('/images/backdrop'), priority: 'low' }),
      expect.objectContaining({ src: expect.stringContaining('/images/logo'), priority: 'low' }),
    ]))
  })
})

test('Continue watching and its hero come from the one list: no title, episode or series reads', async () => {
  class LoadedImage {
    onload: (() => void) | null = null
    onerror: (() => void) | null = null
    fetchPriority = ''
    decode() { return Promise.resolve() }
    set src(_: string) { queueMicrotask(() => this.onload?.()) }
  }
  vi.stubGlobal('Image', LoadedImage)
  const shelf = await home(false, undefined, true, false, false, undefined, true)
  const hero = await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  expect(shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ })).toBeInTheDocument()
  expect(shelf('Continue watching').getByRole('button', { name: /^Saltmarsh/ })).toBeInTheDocument()
  expect(shelf('Continue watching').getByText(/S2 E4/)).toBeInTheDocument()
  expect(within(hero).getByText('S2 E4 · 2024 · Drama')).toBeInTheDocument()
  expect(within(hero).getByText('Play it back.')).toBeInTheDocument() // the series' tagline, from the entry
  // Step to the movie: its backdrop and clear art are the ones in the list.
  fireEvent.click(within(hero).getByRole('button', { name: 'Next: Saltmarsh' }))
  const movie = await screen.findByRole('region', { name: /Resume.*Saltmarsh/i })
  await waitFor(() => expect((movie.querySelector('.hero-fill > .hero-picture') as HTMLElement).style.background).toContain('/images/backdrop'))
  // Past the hero's background preload (1.5 s, then idle).
  await new Promise((resolve) => setTimeout(resolve, 2000))
  const gets = fetched.filter((call) => call.startsWith('GET ')).map((call) => call.replace(/^GET (https?:\/\/[^/]+)?/, ''))
  expect(gets.filter((path) => /\/api\/v1\/(movies|series|episodes)\//.test(path))).toEqual([])
  expect(gets.filter((path) => path.startsWith('/api/v1/continue-watching'))).toHaveLength(1)
}, 10_000)

test('shows a skeleton of the hero and a shelf until Home has loaded', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => { release = resolve })
  await home(false, gate)
  expect((await screen.findByRole('region', { name: 'Loading' })).closest('[aria-busy]')).toHaveAttribute('aria-busy', 'true')
  release()
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  expect(screen.queryByRole('region', { name: 'Loading' })).not.toBeInTheDocument()
})

test.each(['load', 'error'] as const)('keeps the initial hero skeleton until its backdrop reports %s', async (result) => {
  const images: ControlledImage[] = []
  class ControlledImage {
    onload: (() => void) | null = null
    onerror: (() => void) | null = null
    src = ''
    constructor() { images.push(this) }
    decode() { return Promise.resolve() }
  }
  vi.stubGlobal('Image', ControlledImage)
  await home(false, undefined, false, true)
  await waitFor(() => expect(images.some((image) => image.src.includes('/images/initial'))).toBe(true))
  expect(screen.getByRole('region', { name: 'Loading' }).closest('[aria-busy]')).toHaveAttribute('aria-busy', 'true')
  expect(screen.queryByRole('region', { name: /Resume.*Ashfall Tapes/i })).not.toBeInTheDocument()
  const image = images.find((entry) => entry.src.includes('/images/initial'))!
  await act(async () => { if (result === 'load') image.onload?.(); else image.onerror?.(); await Promise.resolve() })
  const hero = await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  const background = (hero.querySelector('.hero-fill > .hero-picture') as HTMLElement).style.background
  if (result === 'load') expect(background).toContain('/images/initial')
  else expect(background).not.toMatch(/url\(|gradient/)
})

test('a title in Continue watching opens at its current episode', async () => {
  const shelf = await home()
  await screen.findAllByRole('button', { name: /^Ashfall Tapes/ })
  fireEvent.click(shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }))
  expect(where()).toBe('/title/t1?resume')
})

test('a movie in Continue watching opens at the top of its page, like any other card', async () => {
  const shelf = await home()
  await screen.findAllByRole('button', { name: /^Saltmarsh/ })
  fireEvent.click(shelf('Continue watching').getByRole('button', { name: /^Saltmarsh/ }))
  expect(where()).toBe('/title/t2')
})

test('the hero title opens the currently featured title', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const title = within(hero).getByRole('link')
  const destination = title.getAttribute('href')
  expect(destination).toMatch(/^\/title\/t[12]$/)
  fireEvent.click(title)
  expect(where()).toBe(destination)
})

test('the same title in another shelf opens at the top of its page', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))) // the row arrives from moss
  expect(where()).toBe('/title/t1')
})

test('Space on the focused Home hero opens its title', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  hero.focus()
  fireEvent.keyDown(hero, { key: ' ' })
  await waitFor(() => expect(where()).toMatch(/^\/title\//))
})

test('Enter on the focused Home hero activates its play action', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const play = within(hero).getByRole('button', { name: /^(Play|Resume)/ })
  const clicked = vi.fn()
  play.addEventListener('click', clicked)
  hero.focus()
  fireEvent.keyDown(hero, { key: 'Enter' })
  expect(clicked).toHaveBeenCalledOnce()
  expect(where()).not.toMatch(/^\/title\//)
})

test('Escape on a title page goes back to Home', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))) // the row arrives from moss
  expect(where()).toBe('/title/t1')
  await screen.findByRole('heading', { level: 1, name: 'Ashfall Tapes' })
  fireEvent.keyDown(document.body, { key: 'Escape' })
  await waitFor(() => expect(where()).toBe('/'))
  await waitFor(() => expect(shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })).toHaveFocus())
})

test('Back restores focus to the Continue watching card', async () => {
  const shelf = await home()
  const card = await waitFor(() => shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }))
  fireEvent.click(card)
  await screen.findByRole('heading', { level: 1, name: 'Ashfall Tapes' })
  fireEvent.click(screen.getByRole('button', { name: 'Back' }))
  await waitFor(() => expect(shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ })).toHaveFocus())
})

test('Escape from playback restores focus to the poster that started it', async () => {
  const tracks = Object.assign([], { addEventListener: vi.fn(), removeEventListener: vi.fn() })
  const original = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'textTracks')
  Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', { configurable: true, get: () => tracks })
  try {
    const shelf = await home(true)
    const card = await waitFor(() => shelf('Continue watching').getByRole('button', { name: /^Saltmarsh/ }))
    card.focus()
    fireEvent.keyDown(card, { key: 'Enter' })
    await waitFor(() => expect(where()).toMatch(/^\/watch\/t2/))
    const player = await screen.findByLabelText('Player')
    fireEvent.keyDown(player, { key: 'Escape' })
    await waitFor(() => expect(where()).toBe('/'))
    await waitFor(() => expect(shelf('Continue watching').getByRole('button', { name: /^Saltmarsh/ })).toHaveFocus())
  } finally {
    if (original) Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', original)
    else Reflect.deleteProperty(HTMLMediaElement.prototype, 'textTracks')
  }
})

test('Escape from hero playback restores the Resume button', async () => {
  const tracks = Object.assign([], { addEventListener: vi.fn(), removeEventListener: vi.fn() })
  const original = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'textTracks')
  Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', { configurable: true, get: () => tracks })
  try {
    await home(true)
    const hero = await screen.findByRole('region', { name: /Resume/ })
    const resume = within(hero).getByRole('button', { name: /^Resume/ })
    resume.focus()
    fireEvent.click(resume)
    await waitFor(() => expect(where()).toMatch(/^\/watch\//))
    fireEvent.keyDown(await screen.findByLabelText('Player'), { key: 'Escape' })
    await waitFor(() => expect(where()).toBe('/'))
    await waitFor(() => expect(within(screen.getByRole('region', { name: /Resume/ })).getByRole('button', { name: /^Resume/ })).toHaveFocus())
  } finally {
    if (original) Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', original)
    else Reflect.deleteProperty(HTMLMediaElement.prototype, 'textTracks')
  }
})

test('hovering the Home hero does not show the keyboard hint, but focusing it does', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const hint = vi.fn()
  document.addEventListener('kow:poster-hint', hint)
  try {
    fireEvent.pointerOver(hero)
    expect(hint).not.toHaveBeenCalled()
    const nav = screen.getByRole('link', { name: 'kownip home' })
    nav.focus()
    fireEvent.keyDown(nav, { key: 'ArrowDown' })
    expect(hint).toHaveBeenCalledTimes(1)
  } finally { document.removeEventListener('kow:poster-hint', hint) }
})

test('hovering posters and episodes does not show keyboard hints', async () => {
  const shelf = await home()
  const poster = await waitFor(() => shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }))
  const hint = vi.fn()
  document.addEventListener('kow:poster-hint', hint)
  try {
    fireEvent.pointerOver(poster)
    expect(hint).not.toHaveBeenCalled()
    fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
    await waitFor(() => expect(document.querySelector('.td-pick')).not.toBeNull())
    hint.mockClear()
    fireEvent.pointerOver(document.querySelector('.td-pick')!)
    expect(hint).not.toHaveBeenCalled()
  } finally { document.removeEventListener('kow:poster-hint', hint) }
})

test('stepping through the focused hero does not restart its hint', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const events: unknown[] = []
  const hint = (event: Event) => events.push((event as CustomEvent<unknown>).detail)
  document.addEventListener('kow:poster-hint', hint)
  try {
    const nav = screen.getByRole('link', { name: 'kownip home' })
    nav.focus()
    events.length = 0
    fireEvent.keyDown(nav, { key: 'ArrowDown' })
    fireEvent.keyDown(hero, { key: 'ArrowRight' })
    fireEvent.pointerOut(hero)
    fireEvent.pointerOver(hero)
    fireEvent.keyDown(hero, { key: 'ArrowLeft' })
    expect(events).toEqual([true])
  } finally { document.removeEventListener('kow:poster-hint', hint) }
})

test('keyboard navigation continues from an episode selected by its thumbnail', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  await screen.findByRole('group', { name: 'Season' })
  await waitFor(() => expect(document.querySelectorAll('.td-pick').length).toBeGreaterThan(2))
  const picks = document.querySelectorAll<HTMLElement>('.td-pick')
  const thumbnail = picks[1]!.closest('.td-ep')!.querySelector<HTMLElement>('.td-th')!
  fireEvent.pointerDown(thumbnail)
  fireEvent.click(thumbnail)
  expect(picks[1]).toHaveFocus()
  expect(picks[1]).toHaveAttribute('aria-expanded', 'true')
  fireEvent.keyDown(picks[1]!, { key: 'ArrowDown' })
  expect(picks[2]).toHaveFocus()
  expect(picks[2]).toHaveAttribute('aria-expanded', 'true')
})

test('Up and Down move through title page sections and episodes', async () => {
  // jsdom has no layout: say the synopsis is cut off, so the hero has its keyboard stop.
  const scrollHeight = vi.spyOn(Element.prototype, 'scrollHeight', 'get').mockReturnValue(100)
  const clientHeight = vi.spyOn(Element.prototype, 'clientHeight', 'get').mockReturnValue(50)
  try {
  const shelf = await home()
  const card = await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))
  fireEvent.click(card)
  const season = await screen.findByRole('group', { name: 'Season' })
  // The season chips themselves, not the info button the chosen one grows.
  const chips = [...season.querySelectorAll<HTMLElement>('.td-chip')]
  const chip = chips[1]!
  fireEvent.click(chip)
  await waitFor(() => expect(document.querySelector('.td-pick')).not.toBeNull())
  const first = document.querySelector<HTMLElement>('.td-pick')!
  const hero = document.querySelector<HTMLElement>('.hero')!
  const action = hero.querySelector<HTMLElement>('.hero-actions button')!
  const nav = screen.getByRole('link', { name: 'kownip home' })
  const back = screen.getByRole('button', { name: 'Back' })
  const stop = document.querySelector<HTMLElement>('.hero-stop')!
  nav.focus()
  fireEvent.keyDown(nav, { key: 'ArrowDown' })
  expect(back).toHaveFocus()
  fireEvent.keyDown(back, { key: 'ArrowDown' })
  expect(stop).toHaveFocus()
  fireEvent.keyDown(stop, { key: 'ArrowDown' })
  expect(action).toHaveFocus()
  fireEvent.keyDown(action, { key: 'ArrowDown' })
  expect(chip).toHaveFocus()
  fireEvent.keyDown(chip, { key: 'ArrowDown' })
  expect(first).toHaveFocus()
  expect(first).toHaveAttribute('aria-expanded', 'true')
  fireEvent.keyDown(first, { key: 'ArrowDown' })
  const second = document.querySelectorAll<HTMLElement>('.td-pick')[1]!
  expect(second).toHaveFocus()
  expect(second).toHaveAttribute('aria-expanded', 'true')
  expect(first).toHaveAttribute('aria-expanded', 'false')
  fireEvent.keyDown(second, { key: 'ArrowUp' })
  expect(first).toHaveFocus()
  expect(first).toHaveAttribute('aria-expanded', 'true')
  fireEvent.keyDown(first, { key: 'ArrowUp' })
  expect(chip).toHaveFocus()
  fireEvent.keyDown(chip, { key: 'ArrowUp' })
  expect(action).toHaveFocus()
  fireEvent.keyDown(action, { key: 'ArrowUp' })
  expect(stop).toHaveFocus()
  fireEvent.keyDown(stop, { key: 'ArrowUp' })
  expect(back).toHaveFocus()
  fireEvent.keyDown(back, { key: 'ArrowUp' })
  expect(nav).toHaveFocus()
  action.focus()
  fireEvent.keyDown(action, { key: 'ArrowDown' })
  fireEvent.keyDown(chip, { key: 'ArrowLeft' })
  expect(chips[0]).toHaveFocus()
  expect(chips[0]).toHaveAttribute('aria-pressed', 'true')
  expect(chip).toHaveAttribute('aria-pressed', 'false')
  await waitFor(() => expect(document.querySelector('.td-scroll')).toHaveAttribute('data-season-transition', 'backward'))
  fireEvent.keyDown(chips[0]!, { key: 'ArrowRight' })
  expect(chip).toHaveFocus()
  expect(chip).toHaveAttribute('aria-pressed', 'true')
  await waitFor(() => expect(document.querySelector('.td-scroll')).toHaveAttribute('data-season-transition', 'forward'))
  } finally { scrollHeight.mockRestore(); clientHeight.mockRestore() }
})

test.each(['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'])('%s starts keyboard navigation on a title page', async (key) => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  await screen.findByRole('group', { name: 'Season' })
  ;(document.activeElement as HTMLElement).blur()
  const action = document.querySelector<HTMLElement>('.hero-actions button')!
  fireEvent.keyDown(document.body, { key })
  expect(action).toHaveFocus()
})

test('keyboard navigation enters the movie hero after clicking its background', async () => {
  const scrollHeight = vi.spyOn(Element.prototype, 'scrollHeight', 'get').mockReturnValue(100)
  const clientHeight = vi.spyOn(Element.prototype, 'clientHeight', 'get').mockReturnValue(50)
  try {
    const shelf = await home()
    fireEvent.click(await waitFor(() => shelf('Continue watching').getByRole('button', { name: /^Saltmarsh/ })))
    const hero = await screen.findByRole('region', { name: 'Saltmarsh' })
    const stop = await waitFor(() => hero.querySelector<HTMLElement>('.hero-stop')!)
    fireEvent.pointerMove(hero, { pointerType: 'mouse' })
    fireEvent.pointerDown(hero, { pointerType: 'mouse' })
    hero.focus()
    fireEvent.keyDown(hero, { key: 'ArrowDown' })
    expect(stop).toHaveFocus()
    fireEvent.keyDown(stop, { key: 'ArrowDown' })
    expect(hero.querySelector('.hero-actions button')).toHaveFocus()
  } finally { scrollHeight.mockRestore(); clientHeight.mockRestore() }
})

test('entering the season chips scrolls the hero just out of view', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  const season = await screen.findByRole('group', { name: 'Season' })
  await waitFor(() => expect(document.querySelector('.td-pick')).not.toBeNull())
  const chip = within(season).getByRole('button', { pressed: true })
  const hero = document.querySelector<HTMLElement>('.hero')!
  const action = hero.querySelector<HTMLElement>('.hero-actions button')!
  const scroll = vi.spyOn(window, 'scrollTo').mockImplementation(() => {})
  vi.spyOn(hero, 'getBoundingClientRect').mockReturnValue({ bottom: 640 } as DOMRect)
  try {
    action.focus()
    fireEvent.keyDown(action, { key: 'ArrowDown' })
    expect(chip).toHaveFocus()
    expect(scroll).toHaveBeenCalledWith({ top: window.scrollY + 640, behavior: 'smooth' })
    scroll.mockClear()
    fireEvent.keyDown(chip, { key: 'ArrowDown' })
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
    expect(chip).toHaveFocus()
    expect(scroll).toHaveBeenCalledWith({ top: window.scrollY + 640, behavior: 'smooth' })
  } finally { scroll.mockRestore() }
})

test('episode list only marks the top edge for fading when scrolled down', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  await waitFor(() => expect(document.querySelector('.td-pick')).not.toBeNull())
  const list = document.querySelector<HTMLElement>('.td-scroll')!
  list.scrollTop = 0
  fireEvent.scroll(list)
  expect(list).not.toHaveAttribute('data-top')
  list.scrollTop = 30
  fireEvent.scroll(list)
  expect(list).toHaveAttribute('data-top')
  list.scrollTop = 0
  fireEvent.scroll(list)
  expect(list).not.toHaveAttribute('data-top')
})

test.each([['mobile', true], ['desktop', false]])('on %s Space on the selected episode opens its details, and Close closes them', async (_device, mobile) => {
  // The old narrow list (821px and below), not the phone layout (760px and below), which has its own rows.
  vi.stubGlobal('matchMedia', vi.fn().mockImplementation((query: string) => ({ matches: mobile && query.includes('max-width') && !query.includes('760px'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  await waitFor(() => expect(document.querySelectorAll('.td-pick').length).toBeGreaterThan(1))
  const first = document.querySelector<HTMLElement>('.td-pick')!
  first.focus()
  await waitFor(() => expect(first).toHaveAttribute('aria-expanded', 'true'))
  expect(document.querySelector('.td-details-panel')).toBeNull()
  fireEvent.keyDown(first, { key: ' ' })
  const panel = await waitFor(() => { const el = document.querySelector<HTMLElement>('.td-details-panel'); expect(el).not.toBeNull(); return el! })
  fireEvent.click(within(panel).getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(document.querySelector('.td-details-panel')).toBeNull())
  vi.unstubAllGlobals()
})

test('episode selection does not start another scroll when its expansion finishes', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  await waitFor(() => expect(document.querySelectorAll('.td-pick').length).toBeGreaterThan(1))
  const [first, second] = [...document.querySelectorAll<HTMLElement>('.td-pick')]
  const row = second!.closest<HTMLElement>('.td-ep')!
  const reveal = vi.fn()
  row.scrollIntoView = reveal
  const pageScroll = vi.spyOn(window, 'scrollBy').mockImplementation(() => {})
  try {
    fireEvent.pointerDown(second!, { pointerType: 'mouse' })
    second!.focus()
    fireEvent.click(second!)
    fireEvent.transitionEnd(row, { propertyName: 'grid-template-columns' })
    expect(reveal).not.toHaveBeenCalled()
    expect(pageScroll).not.toHaveBeenCalled()
    fireEvent.keyDown(second!, { key: 'ArrowUp' })
    expect(first).toHaveFocus()
    fireEvent.transitionEnd(first!.closest('.td-ep')!, { propertyName: 'grid-template-columns' })
    expect(reveal).not.toHaveBeenCalled()
    vi.spyOn(row, 'getBoundingClientRect').mockReturnValue({ top: 900, bottom: 1000 } as DOMRect)
    vi.spyOn(row.closest<HTMLElement>('.td-scroll')!, 'getBoundingClientRect').mockReturnValue({ top: 100, bottom: 700 } as DOMRect)
    fireEvent.keyDown(first!, { key: 'ArrowDown' })
    expect(second).toHaveFocus()
    expect(pageScroll).not.toHaveBeenCalled()
  } finally { pageScroll.mockRestore() }
})

test('an open episode menu keeps Up and Down inside the menu', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  await waitFor(() => expect(document.querySelector('.td-pick')).not.toBeNull())
  const pick = document.querySelector<HTMLElement>('.td-pick')!
  pick.focus()
  const trigger = pick.closest('.td-ep')!.querySelector<HTMLElement>('.td-kebab')!
  trigger.focus()
  fireEvent.click(trigger)
  const menu = await screen.findByRole('menu')
  fireEvent.keyDown(trigger, { key: 'ArrowDown' })
  const items = within(menu).getAllByRole('menuitem')
  expect(items[0]).toHaveFocus()
  fireEvent.keyDown(items[0]!, { key: 'ArrowDown' })
  expect(items[1]).toHaveFocus()
  fireEvent.keyDown(items[1]!, { key: 'ArrowUp' })
  expect(items[0]).toHaveFocus()
})

test('episode arrows visit its controls before the menu and return to the episode', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  await waitFor(() => expect(document.querySelector('.td-pick')).not.toBeNull())
  const pick = document.querySelector<HTMLElement>('.td-pick')!
  pick.focus()
  const row = pick.closest('.td-ep')!
  const controls = [...row.querySelectorAll<HTMLButtonElement>('.td-acts button, .td-kebab')].filter((el) => !el.disabled && !el.closest('[inert]'))
  for (const control of controls) {
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' })
    expect(control).toHaveFocus()
  }
  for (const control of [pick, ...controls.slice(0, -1)].reverse()) {
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowLeft' })
    expect(control).toHaveFocus()
  }
  expect(row).toHaveAttribute('data-episode-playable')
})

test('Enter plays the focused episode and Escape restores it', async () => {
  const tracks = Object.assign([], { addEventListener: vi.fn(), removeEventListener: vi.fn() })
  const historyLength = vi.spyOn(window.history, 'length', 'get').mockReturnValue(3)
  const original = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'textTracks')
  Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', { configurable: true, get: () => tracks })
  try {
    const shelf = await home(true)
    fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
    const season = await screen.findByRole('group', { name: 'Season' })
    fireEvent.click(within(season).getAllByRole('button')[1]!)
    await waitFor(() => expect(document.querySelectorAll('.td-pick').length).toBeGreaterThan(1))
    const pick = document.querySelectorAll<HTMLElement>('.td-pick')[1]!
    const id = pick.closest<HTMLElement>('.td-ep')!.dataset.ep!
    pick.focus()
    fireEvent.keyDown(pick, { key: 'Enter' })
    await waitFor(() => expect(where()).toMatch(/^\/watch\//))
    fireEvent.keyDown(await screen.findByLabelText('Player'), { key: 'Escape' })
    await waitFor(() => expect(where()).toBe('/title/t1'))
    await waitFor(() => {
      const restored = [...document.querySelectorAll<HTMLElement>('.td-ep')].find((row) => row.dataset.ep === id)?.querySelector('.td-pick')
      expect(restored).toHaveFocus()
      expect(restored).toHaveAttribute('aria-expanded', 'true')
    })
  } finally {
    historyLength.mockRestore()
    if (original) Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', original)
    else Reflect.deleteProperty(HTMLMediaElement.prototype, 'textTracks')
  }
})

test('Just added comes from moss, with its poster, and an empty Top rated is left out', async () => {
  const shelf = await home()
  const card = await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))
  expect(card.querySelector<HTMLImageElement>('.hm-art img')?.src).toContain('/api/v1/images/t1')
  expect(screen.queryByRole('heading', { name: 'Top rated' })).toBeNull()
})

test('Continue watching, the collections and the libraries all come from moss, with nothing invented', async () => {
  const shelf = await home()
  const resume = await waitFor(() => shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }))
  expect(resume).toHaveTextContent('S2 E4')
  expect(await screen.findByRole('heading', { name: 'Slow-burn mysteries' })).toBeInTheDocument()
  expect(await screen.findByRole('heading', { name: 'Films' })).toBeInTheDocument()
  for (const invented of ['Mika', 'Kitchen Garden Club', 'Rainy-night picks']) expect(screen.queryByText(new RegExp(invented))).toBeNull()
})

test('the / key opens the search with the cursor in its field, and the field hints at the key until something is typed', async () => {
  await home()
  const trigger = await screen.findByRole('button', { name: 'Search' })
  expect(screen.queryByRole('searchbox')).toBeNull()
  fireEvent.keyDown(document.body, { key: '/' })
  const field = await screen.findByRole('searchbox', { name: 'Search' })
  expect(field).toHaveFocus()
  expect(trigger).toHaveAttribute('aria-expanded', 'true')
  expect(field.parentElement?.querySelector('kbd')).toHaveTextContent('/')
  fireEvent.change(field, { target: { value: 'ash' } })
  expect(field.parentElement?.querySelector('kbd')).toBeNull()
})

test('the / key is just a character while typing in a field', async () => {
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  const field = await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.keyDown(field, { key: '/' })
  expect(screen.getAllByRole('searchbox')).toHaveLength(1)
  fireEvent.keyDown(document.body, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('searchbox')).toBeNull())
})

test('double-clicking the search panel\'s grip enlarges it, and again shrinks it, with a tip saying so', async () => {
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  const grip = (await screen.findByRole('searchbox', { name: 'Search' })).closest('.hm-finder')!.querySelector<HTMLElement>('.hm-grip')!
  const panel = grip.closest<HTMLElement>('.hm-pop-panel')!
  expect(grip).toHaveTextContent('double-click to enlarge')
  expect(panel.style.getPropertyValue('--finder-w')).toBe('620px')
  fireEvent.click(grip, { detail: 2 })
  await waitFor(() => expect(panel.style.getPropertyValue('--finder-w')).toBe('880px'))
  expect(grip).toHaveTextContent('double-click to shrink')
  fireEvent.click(grip, { detail: 2 })
  await waitFor(() => expect(panel.style.getPropertyValue('--finder-w')).toBe('620px'))
})

test('a double click waits for a third click before it resizes', async () => {
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  const grip = (await screen.findByRole('searchbox', { name: 'Search' })).closest('.hm-finder')!.querySelector<HTMLElement>('.hm-grip')!
  const panel = grip.closest<HTMLElement>('.hm-pop-panel')!
  fireEvent.click(grip, { detail: 2 })
  expect(panel.style.getPropertyValue('--finder-w')).toBe('620px') // not yet
  await waitFor(() => expect(panel.style.getPropertyValue('--finder-w')).toBe('880px'))
  fireEvent.click(grip, { detail: 2 }) // the size is kept between tests: put it back
  await waitFor(() => expect(panel.style.getPropertyValue('--finder-w')).toBe('620px'))
})

test('triple-clicking the search panel\'s grip puts it back where it was, and never resizes it', async () => {
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  const grip = (await screen.findByRole('searchbox', { name: 'Search' })).closest('.hm-finder')!.querySelector<HTMLElement>('.hm-grip')!
  const panel = grip.closest<HTMLElement>('.hm-pop-panel')!
  fireEvent.keyDown(grip, { key: 'ArrowDown' })
  await waitFor(() => expect(panel.style.getPropertyValue('--dy')).toBe('16px'))
  for (const detail of [1, 2, 3]) fireEvent.click(grip, { detail })
  await waitFor(() => expect(panel.style.getPropertyValue('--dy')).toBe('0px'))
  expect(panel).toHaveAttribute('data-glide') // the reset glides
  await new Promise((r) => setTimeout(r, 450)) // longer than the wait for a third click
  expect(panel.style.getPropertyValue('--finder-w')).toBe('620px')
})

test('an admin also finds admin hits in Search, under a System filter, and they open in the admin portal', async () => {
  asAdmin = true
  try {
    await home()
    await screen.findByRole('button', { name: 'Search' })
    fireEvent.keyDown(document.body, { key: '/' })
    const field = await screen.findByRole('searchbox', { name: 'Search' })
    expect(screen.getByRole('button', { name: 'System' })).toBeInTheDocument()
    fireEvent.change(field, { target: { value: 'scan' } })
    fireEvent.click(await screen.findByRole('button', { name: /Scan · Films/ }))
    await waitFor(() => expect(where()).toBe('/admin/jobs/j1'))
  } finally {
    asAdmin = false
  }
})

test('a viewer gets no System filter and asks moss for no admin hits', async () => {
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  const field = await screen.findByRole('searchbox', { name: 'Search' })
  expect(screen.queryByRole('button', { name: 'System' })).toBeNull()
  fireEvent.change(field, { target: { value: 'scan' } })
  await new Promise((r) => setTimeout(r, 250)) // longer than the type-ahead pause
  const calls = (fetch as unknown as { mock: { calls: unknown[][] } }).mock.calls
  expect(calls.some(([url]) => String(url).includes('/api/v1/admin/search'))).toBe(false)
})

test('search leaves Tab to the browser and supports arrows within results', async () => {
  localStorage.setItem('kow.recentSearches', JSON.stringify(['dune', 'andor']))
  try {
    await home()
    await screen.findByRole('button', { name: 'Search' })
    fireEvent.keyDown(document.body, { key: '/' })
    const field = await screen.findByRole('searchbox', { name: 'Search' })
    expect(fireEvent.keyDown(field, { key: 'Tab' })).toBe(true)
    fireEvent.keyDown(field, { key: 'ArrowDown' })
    const hits = [...document.querySelectorAll<HTMLElement>('.hm-hit')]
    expect(hits[0]).toHaveFocus()
    fireEvent.keyDown(hits[0]!, { key: 'ArrowDown' })
    expect(hits[1]).toHaveFocus()
    expect(fireEvent.keyDown(hits[1]!, { key: 'Tab', shiftKey: true })).toBe(true)
  } finally {
    localStorage.removeItem('kow.recentSearches')
  }
})

test('Browse opens with focus in its menu and arrow keys navigate it', async () => {
  await home()
  const browse = await screen.findByRole('button', { name: 'Browse libraries' })
  browse.focus()
  fireEvent.click(browse)
  const films = await screen.findByRole('menuitem', { name: 'Films' })
  expect(films).toHaveFocus()
  fireEvent.keyDown(films, { key: 'ArrowDown' })
  expect(films).toHaveFocus()
  fireEvent.keyDown(films, { key: 'Escape' })
  expect(browse).toHaveFocus()
  expect(browse).toHaveAttribute('aria-expanded', 'false')
})

test('hover does not open Browse or Account, but clicking does', async () => {
  await home()
  const browse = await screen.findByRole('button', { name: 'Browse libraries' })
  fireEvent.pointerEnter(browse, { pointerType: 'mouse' })
  expect(browse).toHaveAttribute('aria-expanded', 'false')
  fireEvent.click(browse, { detail: 1 })
  expect(await screen.findByRole('menuitem', { name: 'Films' })).toBeInTheDocument()
  fireEvent.pointerDown(document.body, { pointerType: 'mouse' })
  const account = screen.getByRole('button', { name: 'Account menu' })
  fireEvent.pointerEnter(account, { pointerType: 'mouse' })
  expect(account).toHaveAttribute('aria-expanded', 'false')
  fireEvent.click(account, { detail: 1 })
  expect(await screen.findByRole('menu', { name: 'Account' })).toBeInTheDocument()
})

test('keyboard focus opens Browse and Account without entering their menus', async () => {
  await home()
  const homeButton = await screen.findByRole('button', { name: 'Home' })
  homeButton.focus()
  fireEvent.keyDown(homeButton, { key: 'ArrowRight' })
  const browse = screen.getByRole('button', { name: 'Browse libraries' })
  expect(browse).toHaveFocus()
  expect(browse).toHaveAttribute('aria-expanded', 'true')
  expect(await screen.findByRole('menuitem', { name: 'Films' })).toBeInTheDocument()
  expect(browse).toHaveFocus()
  const account = screen.getByRole('button', { name: 'Account menu' })
  for (let i = 0; i < 6 && document.activeElement !== account; i++) fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' })
  expect(account).toHaveFocus()
  expect(account).toHaveAttribute('aria-expanded', 'true')
  expect(await screen.findByRole('menu', { name: 'Account' })).toBeInTheDocument()
  expect(account).toHaveFocus()
  fireEvent.keyDown(account, { key: 'ArrowDown' })
  const first = within(screen.getByRole('menu', { name: 'Account' })).getAllByRole('menuitem')[0]!
  expect(first).toHaveFocus()
  fireEvent.keyDown(first, { key: 'ArrowUp' })
  expect(account).toHaveFocus()
  expect(account).toHaveAttribute('aria-expanded', 'true')
})

test('pointer hover cannot open navbar menus during keyboard navigation', async () => {
  await home()
  const homeButton = await screen.findByRole('button', { name: 'Home' })
  const browse = screen.getByRole('button', { name: 'Browse libraries' })
  const account = screen.getByRole('button', { name: 'Account menu' })
  fireEvent.pointerOver(browse, { pointerType: 'mouse', clientX: 10, clientY: 10 })
  homeButton.focus()
  fireEvent.keyDown(homeButton, { key: 'ArrowLeft' })
  fireEvent.pointerOver(browse, { pointerType: 'mouse', clientX: 10, clientY: 10 })
  fireEvent.pointerOver(account, { pointerType: 'mouse', clientX: 10, clientY: 10 })
  expect(browse).toHaveAttribute('aria-expanded', 'false')
  expect(account).toHaveAttribute('aria-expanded', 'false')
  fireEvent.pointerMove(browse, { pointerType: 'mouse', clientX: 20, clientY: 10 })
  expect(browse).toHaveAttribute('aria-expanded', 'false')
  fireEvent.pointerDown(document.body, { pointerType: 'mouse' })
  fireEvent.pointerMove(browse, { pointerType: 'mouse', clientX: 21, clientY: 10 })
  expect(browse).toHaveAttribute('aria-expanded', 'false')
})

test('typing a query marks the first result, and Enter in the field opens it', async () => {
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  const field = await screen.findByRole('searchbox', { name: 'Search' })
  expect(document.querySelector('[data-pick]')).toBeNull()
  fireEvent.change(field, { target: { value: 'dune' } })
  // no titles in this mock moss, so the first result is the link to the search page
  await waitFor(() => expect(document.querySelector('.hm-hit')).toHaveAttribute('data-pick'))
  fireEvent.keyDown(field, { key: 'Enter' })
  await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent('/search?q=dune'))
})

test('Tab and Shift+Tab keep normal browser navigation on Home', async () => {
  await home()
  const nav = await screen.findByRole('button', { name: 'Search' })
  nav.focus()
  expect(fireEvent.keyDown(nav, { key: 'Tab' })).toBe(true)
  expect(fireEvent.keyDown(nav, { key: 'Tab', shiftKey: true })).toBe(true)
})

test.each(['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'])('%s starts keyboard navigation at the hero when nothing has focus', async (key) => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  fireEvent.keyDown(document.body, { key })
  expect(hero).toHaveFocus()
  expect(hero).toHaveClass('hm-scope-pulse')
})

test('scrolling the hero row to the middle leaves hero keyboard focus', async () => {
  await home(false, undefined, false, false, true)
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const row = await waitFor(() => {
    const found = document.querySelector<HTMLElement>('.hm-row[data-hero-row]')
    expect(found).not.toBeNull()
    return found!
  })
  const canvas = hero.closest<HTMLElement>('.canvas')!
  vi.spyOn(canvas, 'getBoundingClientRect').mockReturnValue({ top: 100, height: 800 } as DOMRect)
  const bounds = vi.spyOn(row, 'getBoundingClientRect').mockReturnValue({ top: 501 } as DOMRect)
  fireEvent.keyDown(document.body, { key: 'ArrowDown' })
  expect(hero).toHaveFocus()
  canvas.scrollTop = 100
  fireEvent.scroll(canvas)
  expect(hero).toHaveFocus()
  bounds.mockReturnValue({ top: 500 } as DOMRect)
  canvas.scrollTop = 101
  fireEvent.scroll(canvas)
  expect(hero).not.toHaveFocus()
})

test('Up and Down move between the navigation, hero, actions and rows', async () => {
  const shelf = await home()
  const poster = await waitFor(() => shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }))
  const hint = vi.fn()
  document.addEventListener('kow:poster-hint', hint, { once: true })
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const action = within(hero).getAllByRole('button')[0]!
  const nav = screen.getByRole('link', { name: 'kownip home' })
  nav.focus()
  fireEvent.keyDown(nav, { key: 'ArrowDown' })
  expect(hero).toHaveFocus()
  expect(hero).toHaveClass('hm-scope-pulse')
  fireEvent.keyDown(hero, { key: 'ArrowDown' })
  expect(action).toHaveFocus()
  expect(action).toHaveClass('hm-scope-pulse')
  fireEvent.keyDown(action, { key: 'ArrowDown' })
  expect(poster).toHaveFocus()
  expect(poster).toHaveClass('hm-scope-pulse')
  expect(hint).toHaveBeenCalledOnce()
  fireEvent.keyDown(poster, { key: 'ArrowUp' })
  expect(action).toHaveFocus()
  fireEvent.keyDown(action, { key: 'ArrowUp' })
  expect(hero).toHaveFocus()
  fireEvent.keyDown(hero, { key: 'ArrowUp' })
  expect(nav).toHaveFocus()
})

test('desktop Home skips the backdrop but keeps its buttons in keyboard navigation', async () => {
  let wide = true
  const listeners = new Set<() => void>()
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({
    get matches() { return query.includes('761px') && wide },
    media: query,
    addEventListener: (_type: string, listener: () => void) => listeners.add(listener),
    removeEventListener: (_type: string, listener: () => void) => listeners.delete(listener),
  })))
  const shelf = await home()
  const hero = await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  const card = await shelf('Continue watching').findByRole('button', { name: /^Ashfall Tapes/ })
  const nav = screen.getByRole('link', { name: 'kownip home' })
  const action = within(hero).getByRole('button', { name: /^Resume/ })
  expect(within(hero).getAllByRole('button').every((button) => button.tabIndex === 0)).toBe(true)
  nav.focus()
  fireEvent.keyDown(nav, { key: 'ArrowDown' })
  expect(action).toHaveFocus()
  fireEvent.keyDown(action, { key: 'ArrowDown' })
  expect(card).toHaveFocus()
  fireEvent.keyDown(card, { key: 'ArrowUp' })
  expect(action).toHaveFocus()
  fireEvent.keyDown(action, { key: 'ArrowUp' })
  expect(nav).toHaveFocus()
  act(() => { wide = false; listeners.forEach((listener) => listener()) })
  expect(within(hero).getAllByRole('button').every((button) => button.tabIndex === 0)).toBe(true)
  fireEvent.keyDown(nav, { key: 'ArrowDown' })
  expect(hero).toHaveFocus()
  act(() => { wide = true; listeners.forEach((listener) => listener()) })
  expect(card).toHaveFocus()
})

test('desktop Safari moves focus immediately and delays backdrop changes while navigating cards', async () => {
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('761px'), addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  vi.stubGlobal('CSS', { supports: () => true })
  const shelf = await home()
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  const first = await shelf('Continue watching').findByRole('button', { name: /^Ashfall Tapes/ })
  const second = await shelf('Continue watching').findByRole('button', { name: /^Saltmarsh/ })
  first.focus()
  fireEvent.keyDown(first, { key: 'ArrowRight' })
  expect(second).toHaveFocus()
  expect(screen.getByRole('region', { name: /Resume.*Ashfall Tapes/i })).toBeInTheDocument()
  expect(await screen.findByRole('region', { name: /Resume.*Saltmarsh/i })).toBeInTheDocument()
  fireEvent.keyDown(second, { key: 'ArrowLeft' })
  expect(first).toHaveFocus()
  fireEvent.keyDown(first, { key: 'ArrowUp' })
  await act(() => new Promise((resolve) => setTimeout(resolve, 450)))
  expect(screen.getByRole('region', { name: /Resume.*Saltmarsh/i })).toBeInTheDocument()
})

test('the poster hint reappears when returning from the hero actions', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const action = within(hero).getAllByRole('button')[0]!
  const events: boolean[] = []
  const hint = (event: Event) => events.push((event as CustomEvent<boolean>).detail)
  document.addEventListener('kow:poster-hint', hint)
  try {
    action.focus()
    fireEvent.keyDown(action, { key: 'ArrowDown' })
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
    fireEvent.keyDown(action, { key: 'ArrowDown' })
    expect(events.filter(Boolean)).toHaveLength(2)
    expect(events.at(-1)).toBe(true)
  } finally { document.removeEventListener('kow:poster-hint', hint) }
})

test('moving from the Home hero to its buttons dismisses the hint', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const events: unknown[] = []
  const hint = (event: Event) => events.push((event as CustomEvent<unknown>).detail)
  document.addEventListener('kow:poster-hint', hint)
  try {
    const nav = screen.getByRole('link', { name: 'kownip home' })
    nav.focus()
    fireEvent.keyDown(nav, { key: 'ArrowDown' })
    fireEvent.keyDown(hero, { key: 'ArrowDown' })
    expect(events).toEqual([true, false])
  } finally { document.removeEventListener('kow:poster-hint', hint) }
})

test('scrolling pointer events cannot dismiss the hint after quickly entering the rows', async () => {
  const shelf = await home()
  const poster = await waitFor(() => shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }))
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const events: unknown[] = []
  const hint = (event: Event) => events.push((event as CustomEvent<unknown>).detail)
  document.addEventListener('kow:poster-hint', hint)
  try {
    screen.getByRole('link', { name: 'kownip home' }).focus()
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
    fireEvent.keyDown(hero, { key: 'ArrowDown' })
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
    expect(poster).toHaveFocus()
    fireEvent.pointerOut(hero)
    fireEvent.pointerOver(hero)
    expect(events).toEqual([true, false, false, true])
  } finally { document.removeEventListener('kow:poster-hint', hint) }
})

test('entering Home hero buttons from navigation dismisses any hint', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const action = within(hero).getAllByRole('button')[0]!
  const events: unknown[] = []
  const hint = (event: Event) => events.push((event as CustomEvent<unknown>).detail)
  document.addEventListener('kow:poster-hint', hint)
  try {
    screen.getByRole('link', { name: 'kownip home' }).focus()
    action.focus()
    expect(events.at(-1)).toBe(false)
  } finally { document.removeEventListener('kow:poster-hint', hint) }
})

test('episode hint starts on entering the list and dismisses on leaving it', async () => {
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  const season = await screen.findByRole('group', { name: 'Season' })
  await waitFor(() => expect(document.querySelectorAll('.td-pick').length).toBeGreaterThan(1))
  const chip = within(season).getByRole('button', { pressed: true })
  const events: unknown[] = []
  const hint = (event: Event) => events.push((event as CustomEvent<unknown>).detail)
  document.addEventListener('kow:poster-hint', hint)
  try {
    chip.focus()
    fireEvent.keyDown(chip, { key: 'ArrowDown' })
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowUp' })
    expect(events).toEqual(['episode', false])
  } finally { document.removeEventListener('kow:poster-hint', hint) }
})

test('moving between poster rows centers the destination', async () => {
  const shelf = await home()
  const first = await waitFor(() => shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }))
  const next = await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))
  const scroll = vi.fn()
  next.scrollIntoView = scroll
  first.focus()
  fireEvent.keyDown(first, { key: 'ArrowDown' })
  expect(next).toHaveFocus()
  expect(next).toHaveClass('hm-scope-pulse')
  expect(scroll).toHaveBeenCalledWith({ behavior: 'smooth', block: 'center', inline: 'nearest' })
})

test('the hero has a next arrow that steps to the next title in its row, and comes back round', async () => {
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const first = hero.getAttribute('aria-label')
  const next = within(hero).getByRole('button', { name: /^Next: / })
  fireEvent.click(next)
  await waitFor(() => expect(screen.getByRole('region', { name: /Resume|Featured/ }).getAttribute('aria-label')).not.toBe(first))
  fireEvent.click(within(screen.getByRole('region', { name: /Resume|Featured/ })).getByRole('button', { name: /^Next: / }))
  await waitFor(() => expect(screen.getByRole('region', { name: /Resume|Featured/ }).getAttribute('aria-label')).toBe(first))
})

test('arrow keys step through the hero after its content loads', async () => {
  let release!: () => void
  const gate = new Promise<void>((resolve) => { release = resolve })
  await home(false, gate)
  expect(screen.queryByRole('region', { name: /Resume|Featured/ })).not.toBeInTheDocument()
  release()
  const hero = await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  hero.focus()
  fireEvent.keyDown(hero, { key: 'ArrowRight' })
  await screen.findByRole('region', { name: /Resume.*Saltmarsh/i })
  fireEvent.keyDown(hero, { key: 'ArrowLeft' })
  await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
})

test('hero steps wait for artwork while repeated keys supersede pending steps', async () => {
  await home(false, undefined, true)
  const hero = await screen.findByRole('region', { name: /Resume.*Ashfall Tapes/i })
  const images: ControlledImage[] = []
  class ControlledImage {
    onload: (() => void) | null = null
    onerror: (() => void) | null = null
    src = ''
    constructor() { images.push(this) }
    decode() { return Promise.resolve() }
  }
  vi.stubGlobal('Image', ControlledImage)
  hero.focus()
  fireEvent.keyDown(hero, { key: 'ArrowRight' })
  await waitFor(() => expect(images.some((image) => image.src.includes('/images/backdrop'))).toBe(true))
  const first = images.find((image) => image.src.includes('/images/backdrop'))!
  expect(hero).toHaveAttribute('aria-label', expect.stringMatching(/Ashfall Tapes/))
  fireEvent.keyDown(hero, { key: 'ArrowLeft', repeat: true })
  expect(hero).toHaveAttribute('aria-label', expect.stringMatching(/Ashfall Tapes/))
  await act(async () => { first.onload?.(); await Promise.resolve() })
  expect(hero).toHaveAttribute('aria-label', expect.stringMatching(/Ashfall Tapes/))
  fireEvent.keyDown(hero, { key: 'ArrowRight', repeat: true })
  await waitFor(() => expect(hero).toHaveAttribute('aria-label', expect.stringMatching(/Saltmarsh/)))
  expect((hero.querySelector('.hero-fill > .hero-picture') as HTMLElement).style.background).toContain('/images/backdrop')
})

test('keyboard navigation tracks the hero title in its source row', async () => {
  const shelf = await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  const row = shelf('Continue watching').getByRole('button', { name: /^Ashfall Tapes/ }).closest('.hm-row')!
  const first = row.querySelector('[data-hero-current]')
  expect(first).not.toBeNull()
  expect(row).toHaveAttribute('data-hero-row')
  fireEvent.click(within(hero).getByRole('button', { name: /^Next: / }))
  await waitFor(() => expect(row.querySelector('[data-hero-current]')).not.toBe(first))
  const current = row.querySelector('[data-hero-current] .hm-open')
  hero.focus()
  fireEvent.keyDown(hero, { key: 'ArrowDown' })
  fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' })
  expect(current).toHaveFocus()
})


test('Enter on an empty search opens the search page', async () => {
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  const field = await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.keyDown(field, { key: 'Enter' })
  await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent(/^\/search$/))
})

test('the first time search opens, a tip spotlights the / shortcut once', async () => {
  localStorage.removeItem('kow.tip.slash')
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  expect(await screen.findByRole('dialog', { name: 'Tip: search shortcut' })).toBeInTheDocument()
  const gotIt = screen.getByRole('button', { name: 'Got it' })
  fireEvent.pointerDown(gotIt)
  fireEvent.click(gotIt)
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Tip: search shortcut' })).toBeNull())
  expect(screen.getByRole('searchbox', { name: 'Search' })).toHaveFocus() // search stays open, ready to type in
  expect(localStorage.getItem('kow.tip.slash')).toBe('1')
})

test('Escape on the tip closes only the tip, and typing still reaches the search', async () => {
  localStorage.removeItem('kow.tip.slash')
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  await screen.findByRole('dialog', { name: 'Tip: search shortcut' })
  fireEvent.keyDown(document.body, { key: 'Escape' })
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Tip: search shortcut' })).toBeNull())
  const field = screen.getByRole('searchbox', { name: 'Search' })
  expect(field).toHaveFocus()
  fireEvent.change(field, { target: { value: 'dune' } })
  expect(field).toHaveValue('dune')
})

test('a dotted query suggests the settings areas and then the keys, and a suggestion fills the field', async () => {
  await home()
  await screen.findByRole('button', { name: 'Search' })
  fireEvent.keyDown(document.body, { key: '/' })
  const field = await screen.findByRole('searchbox', { name: 'Search' })
  fireEvent.change(field, { target: { value: '.' } })
  fireEvent.click(await screen.findByRole('button', { name: 'playback.' }))
  expect(field).toHaveValue('playback.')
  fireEvent.click(await screen.findByRole('button', { name: 'playback.audio_language' }))
  expect(field).toHaveValue('playback.audio_language')
})

/** A 390px phone: every phone query matches, hover does not. */
const phoneWidth = () => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width') && !query.includes('prefers-reduced-motion'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))

test.each([
  ['a wide screen', () => {}, { block: 'center', inline: 'nearest', behavior: 'smooth' }],
  ['a phone', phoneWidth, { block: 'nearest', inline: 'nearest', behavior: 'instant' }],
] as const)('back on Home, the opened card takes focus and scrolls into view once, on %s', async (_, width, how) => {
  width()
  const scrolled: unknown[][] = []
  const before = Element.prototype.scrollIntoView
  Element.prototype.scrollIntoView = function (...args) { if (this.matches('.hm-open')) scrolled.push(args) }
  try {
    rememberCardFocus({ shelf: 'Just added', id: 't1' })
    const shelf = await home()
    await waitFor(() => expect(shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })).toHaveFocus())
    await screen.findByRole('region', { name: /Resume/ }) // Home has rendered again since
    expect(scrolled).toEqual([[how]])
  } finally { Element.prototype.scrollIntoView = before }
})

test('at phone width a poster tap opens its title at once, with no hero preview first', async () => {
  phoneWidth()
  const shelf = await home()
  const card = await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ }))
  fireEvent.pointerEnter(card.closest('.hm-card')!, { pointerType: 'touch' })
  fireEvent.click(card)
  expect(where()).toBe('/title/t1')
})

test('at phone width the hero has no arrows and shows a page indicator; the phone chrome replaces the bar', async () => {
  phoneWidth()
  await home()
  const hero = await screen.findByRole('region', { name: /Resume|Featured/ })
  await waitFor(() => expect(hero.querySelector('.hm-pages')).not.toBeNull())
  expect(hero.querySelectorAll('.hm-pages i[data-on]')).toHaveLength(1)
  expect(document.querySelector('.hm-bar')).toBeNull()
  expect(screen.getByRole('navigation', { name: 'Main' })).toBeInTheDocument()
  expect(screen.getByRole('link', { name: 'kownip home' })).toBeInTheDocument()
})

test('at phone width the hero Resume button has a dot before the episode, and a tap opens the whole overview', async () => {
  phoneWidth()
  await home()
  const hero = await screen.findByRole('region', { name: /Resume/ })
  const page = await waitFor(() => { const el = hero.querySelector<HTMLElement>('.ph-page[data-current]'); expect(el).not.toBeNull(); return el! })
  expect(within(page).getByRole('button', { name: /^Resume · \S/ })).toBeInTheDocument()
  const lede = await waitFor(() => { const el = page.querySelector<HTMLButtonElement>('.ph-lede'); expect(el).not.toBeNull(); return el! })
  expect(lede).toHaveTextContent('A box of tapes turns up in the ash.') // the series' overview, from the entry
  expect(lede).toHaveAttribute('aria-expanded', 'false')
  fireEvent.click(lede)
  expect(lede).toHaveAttribute('aria-expanded', 'true')
  fireEvent.click(lede)
  expect(lede).toHaveAttribute('aria-expanded', 'false')
})

test('at phone width the title page has no hero: a header, then the season chips and the episodes in one list', async () => {
  phoneWidth()
  const shelf = await home()
  fireEvent.click(await waitFor(() => shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/ })))
  const header = await screen.findByRole('banner', { name: 'Ashfall Tapes' })
  expect(header).toHaveClass('td-ph')
  expect(document.querySelector('.td .hero')).toBeNull()
  // A sheet over Home: its round X closes it, and Home stays underneath.
  const sheet = screen.getByRole('dialog', { name: 'Ashfall Tapes' })
  expect(within(sheet).getByRole('button', { name: 'Close' })).toBeInTheDocument()
  expect(shelf('Just added').getByRole('button', { name: /^Ashfall Tapes/, hidden: true })).toBeInTheDocument()
})

test('a deleted title leaves Home rows, Continue watching and the stored rows before moss answers', async () => {
  let answer!: (response: Response) => void
  deleteAnswer = new Promise((resolve) => { answer = resolve })
  const shelf = await home()
  await waitFor(() => expect(shelf('Continue watching').getAllByText('Ashfall Tapes').length).toBeGreaterThan(0))
  expect(shelf('Just added').getByText('Ashfall Tapes')).toBeInTheDocument()
  const stored = () => Object.keys(localStorage).filter((key) => key.startsWith('kow.home.copy:')).map((key) => localStorage.getItem(key)).join('')
  await waitFor(() => expect(stored()).toContain('"t1"'))
  const toast = vi.fn()
  const done = deleteTitleNow(lastClient, { kind: 'series', id: 't1', title: 'Ashfall Tapes' }, { deleteFiles: false, exclude: true }, toast)
  // Moss has not answered: the title is gone already, from the shelves and from the stored rows.
  await waitFor(() => expect(screen.queryByRole('heading', { name: 'Just added' })).toBeNull())
  expect(shelf('Continue watching').queryByText('Ashfall Tapes')).toBeNull()
  expect(shelf('Continue watching').getAllByText('Saltmarsh').length).toBeGreaterThan(0)
  expect(stored()).not.toContain('"t1"')
  const from = fetched.length
  gone.add('t1')
  await act(async () => { answer(new Response(null, { status: 204 })); await done })
  // The lists load again, but the deleted title's own queries are not asked again.
  await waitFor(() => expect(fetched.slice(from).some((call) => call.includes('/api/v1/continue-watching'))).toBe(true))
  expect(fetched.slice(from).filter((call) => /\/(series|movies)\/t1\b/.test(call))).toEqual([])
  expect(toast).not.toHaveBeenCalled()
  deleteAnswer = Promise.resolve(new Response(null, { status: 204 }))
})

test('a title moss refuses to delete comes back, with a toast', async () => {
  let answer!: (response: Response) => void
  deleteAnswer = new Promise((resolve) => { answer = resolve })
  const shelf = await home()
  await waitFor(() => expect(shelf('Continue watching').getAllByText('Saltmarsh').length).toBeGreaterThan(0))
  const toast = vi.fn()
  const done = deleteTitleNow(lastClient, { kind: 'movie', id: 't2', title: 'Saltmarsh' }, { deleteFiles: false, exclude: true }, toast)
  await waitFor(() => expect(shelf('Continue watching').queryByText('Saltmarsh')).toBeNull())
  await act(async () => { answer(new Response(JSON.stringify({ error: { code: 'library_busy', message: 'busy' } }), { status: 409 })); await done })
  await waitFor(() => expect(shelf('Continue watching').getAllByText('Saltmarsh').length).toBeGreaterThan(0))
  expect(toast).toHaveBeenCalledWith(expect.stringMatching(/^Couldn't delete "Saltmarsh"\./), { lasting: true })
  deleteAnswer = Promise.resolve(new Response(null, { status: 204 }))
})

const savedHome = (scope: string, over: Record<string, unknown> = {}) => localStorage.setItem(`kow.home.copy:${scope}`, JSON.stringify({
  v: 1, at: Date.now(), shelves: [], deferred: {}, fixed: { just_added: [], top_rated: [] }, ...over,
}))
const savedCard = (id: string) => ({ id, title: id, year: 2020, kind: 'movie', genres: [], hue: 1, meta: '', playable: true })
const mine = () => `${location.origin}:u2`

test('a second visit paints the saved shelves before moss answers, then the answers replace them', async () => {
  savedHome(mine(), {
    fixed: { just_added: [savedCard('Saved fixed')], top_rated: [] },
    shelves: [{ id: 'c1', name: 'Slow-burn mysteries', kind: 'collection' }, { id: 'l1', name: 'Films', kind: 'library', to: '/library/l1' }],
    deferred: { 'library:l1': [savedCard('Saved film')], 'collection:c1': [savedCard('Saved mystery')] },
  })
  let open!: () => void
  rowGate = new Promise((resolve) => { open = resolve })
  const shelf = await home()
  await screen.findByRole('heading', { name: 'Just added' })
  expect(shelf('Just added').getAllByText('Saved fixed').length).toBeGreaterThan(0)
  expect(shelf('Films').getAllByText('Saved film').length).toBeGreaterThan(0)
  expect(shelf('Slow-burn mysteries').getAllByText('Saved mystery').length).toBeGreaterThan(0)
  expect(fetched.some((call) => /\/api\/v1\/(libraries|rows)/.test(call))).toBe(true) // asked at once, not held back by the copy
  open()
  await waitFor(() => expect(shelf('Just added').queryAllByText('Saved fixed')).toEqual([]))
  expect(shelf('Just added').getAllByText('Ashfall Tapes').length).toBeGreaterThan(0)
  await waitFor(() => expect(shelf('Films').queryAllByText('Saved film')).toEqual([]))
  expect(shelf('Films').getAllByText('Ashfall Tapes').length).toBeGreaterThan(0)
})

test('another user or another server on the same browser never sees the saved titles', async () => {
  savedHome(`${location.origin}:someone-else`, { fixed: { just_added: [savedCard('Secret of another user')], top_rated: [] }, shelves: [{ id: 'l1', name: 'Secret library', kind: 'library' }] })
  savedHome(`https://another.test:u2`, { fixed: { just_added: [savedCard('Secret of another server')], top_rated: [] } })
  savedHome(mine(), { fixed: { just_added: [savedCard('Mine')], top_rated: [] } })
  rowGate = new Promise(() => {})
  const shelf = await home()
  await screen.findByRole('heading', { name: 'Just added' })
  expect(shelf('Just added').getAllByText('Mine').length).toBeGreaterThan(0)
  expect(document.body.textContent).not.toContain('Secret')
})

test('a library that moss no longer lists leaves Home with its first answer, and leaves the copy with the next write', async () => {
  savedHome(mine(), {
    shelves: [{ id: 'l1', name: 'Films', kind: 'library', to: '/library/l1' }, { id: 'l9', name: 'Hidden films', kind: 'library', to: '/library/l9' }],
    deferred: { 'library:l1': [savedCard('Saved film')], 'library:l9': [savedCard('Hidden title')] },
  })
  let open!: () => void
  rowGate = new Promise((resolve) => { open = resolve })
  const shelf = await home()
  expect(await screen.findByRole('heading', { name: 'Hidden films' })).toBeInTheDocument()
  open()
  await waitFor(() => expect(screen.queryByRole('heading', { name: 'Hidden films' })).toBeNull())
  expect(shelf('Films').getAllByText('Ashfall Tapes').length).toBeGreaterThan(0)
  await waitFor(() => expect(localStorage.getItem(`kow.home.copy:${mine()}`)).toContain('Ashfall Tapes'))
  expect(localStorage.getItem(`kow.home.copy:${mine()}`)).not.toContain('Hidden')
})

test('what Home loaded is saved in one write: the fixed rows, the shelves, their cards, Continue watching and the hero', async () => {
  rowDelay = 60 // the shelves' cards load after the shelves, so a write at each answer would be two
  const set = vi.spyOn(Storage.prototype, 'setItem')
  await home()
  await waitFor(() => expect(localStorage.getItem(`kow.home.copy:${mine()}`)).toContain('Ashfall Tapes'))
  await new Promise((resolve) => setTimeout(resolve, 900))
  expect(set.mock.calls.filter(([key]) => String(key).startsWith('kow.home.')).length).toBe(1)
  const copy = JSON.parse(localStorage.getItem(`kow.home.copy:${mine()}`)!)
  expect(Object.keys(copy.fixed)).toEqual(['just_added', 'top_rated'])
  expect(copy.shelves.map((s: { name: string }) => s.name)).toEqual(['Slow-burn mysteries', 'Films'])
  expect(Object.keys(copy.deferred)).toEqual(['collection:c1', 'library:l1'])
  expect(copy.continue.map((t: { title: string; playId: string }) => [t.title, t.playId])).toEqual([['Ashfall Tapes', 'e1'], ['Saltmarsh', 't2']])
  expect(Object.keys(copy.heroes)).toEqual(['series:t1'])
})

const savedContinue = (id: string, title: string, playId: string, label: string, kind: 'movie' | 'series' = 'series') => ({
  ...savedCard(id), title, kind, playId, resume: { label, pos: 0.9, left: '1 min left' },
})
/** The player needs a text track list, which jsdom does not have. */
async function withPlayer(run: () => Promise<void>) {
  const tracks = Object.assign([], { addEventListener: vi.fn(), removeEventListener: vi.fn() })
  const original = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'textTracks')
  Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', { configurable: true, get: () => tracks })
  try { await run() } finally {
    if (original) Object.defineProperty(HTMLMediaElement.prototype, 'textTracks', original)
    else Reflect.deleteProperty(HTMLMediaElement.prototype, 'textTracks')
  }
}

test('a second visit paints Continue watching and the hero before moss answers, then the answers replace them', async () => {
  savedHome(mine(), { continue: [savedContinue('t1', 'Ashfall Tapes', 'e0', 'S1 E1')], heroes: { 'series:t1': { tagline: 'Saved tagline' } } })
  let open!: () => void
  const gate = new Promise<void>((resolve) => { open = resolve })
  let openHero!: () => void
  heroGate = new Promise((resolve) => { openHero = resolve })
  const shelf = await home(false, gate)
  const hero = await screen.findByRole('region', { name: 'Resume Ashfall Tapes' })
  expect(within(hero).getByText('Saved tagline')).toBeInTheDocument()
  expect(shelf('Continue watching').getByText('S1 E1 · 1 min left')).toBeInTheDocument()
  open()
  openHero()
  await waitFor(() => expect(shelf('Continue watching').getByText(/S2 E4/)).toBeInTheDocument())
  expect(shelf('Continue watching').getAllByText('Saltmarsh').length).toBeGreaterThan(0)
  expect(screen.queryByText('Saved tagline')).toBeNull()
})

test('Play on a saved card never plays the saved item: it waits for moss and plays the one it names now', async () => {
  savedHome(mine(), { continue: [savedContinue('t1', 'Ashfall Tapes', 'e0', 'S1 E1')] })
  let open!: () => void
  const gate = new Promise<void>((resolve) => { open = resolve })
  await withPlayer(async () => {
    const shelf = await home(true, gate)
    fireEvent.click(await waitFor(() => shelf('Continue watching').getByRole('button', { name: 'Play Ashfall Tapes' })))
    await new Promise((resolve) => setTimeout(resolve, 100))
    expect(where()).toBe('/') // moss has not answered: nothing plays, and not the saved item
    open()
    await waitFor(() => expect(where()).toMatch(/^\/watch\/e1/))
    expect(fetched.some((call) => call.includes('/e0'))).toBe(false)
  })
})

test('Resume in the hero never plays the saved item either', async () => {
  savedHome(mine(), { continue: [savedContinue('t1', 'Ashfall Tapes', 'e0', 'S1 E1')] })
  let open!: () => void
  const gate = new Promise<void>((resolve) => { open = resolve })
  await withPlayer(async () => {
    await home(true, gate)
    const hero = await screen.findByRole('region', { name: 'Resume Ashfall Tapes' })
    fireEvent.click(within(hero).getByRole('button', { name: 'Resume S1 E1' }))
    await new Promise((resolve) => setTimeout(resolve, 100))
    expect(where()).toBe('/')
    open()
    await waitFor(() => expect(where()).toMatch(/^\/watch\/e1/))
  })
})

test('a card that moss no longer lists leaves with the answer, and the hero follows the first card that is left', async () => {
  savedHome(mine(), { continue: [savedContinue('gone', 'Finished Show', 'g1', 'S3 E9'), savedContinue('t1', 'Ashfall Tapes', 'e1', 'S2 E4')], heroes: { 'series:gone': {} } })
  let open!: () => void
  const gate = new Promise<void>((resolve) => { open = resolve })
  const shelf = await home(false, gate)
  expect(await screen.findByRole('region', { name: 'Resume Finished Show' })).toBeInTheDocument()
  expect(shelf('Continue watching').getAllByText('Finished Show').length).toBeGreaterThan(0)
  open()
  await waitFor(() => expect(shelf('Continue watching').queryAllByText('Finished Show')).toEqual([]))
  expect(await screen.findByRole('region', { name: 'Resume Ashfall Tapes' })).toBeInTheDocument()
  expect(screen.queryByRole('region', { name: 'Resume Finished Show' })).toBeNull()
})


test('with no library an admin is sent to add one', async () => {
  asAdmin = true
  noTitles = true
  libraries = []
  await home()
  expect(await screen.findByRole('heading', { level: 1, name: 'Add your first library' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('link', { name: 'Add a library' }))
  expect(where()).toBe('/admin/library?add')
})

test('with nothing to watch a viewer gets no admin link', async () => {
  noTitles = true
  libraries = []
  await home()
  expect(await screen.findByRole('heading', { level: 1, name: 'Nothing to watch yet' })).toBeInTheDocument()
  expect(screen.queryByRole('link', { name: 'Add a library' })).not.toBeInTheDocument()
})

test('with libraries that hold no titles an admin is sent to the scans', async () => {
  asAdmin = true
  noTitles = true
  libraries = [{ id: 'l1', name: 'Films', kind: 'movies', counts: { movies: 0, files: 0, unprobed: 0, unmatched: 0 } }]
  await home()
  expect(await screen.findByRole('heading', { level: 1, name: 'No titles yet' })).toBeInTheDocument()
  expect(screen.getByRole('link', { name: 'View scans' })).toHaveAttribute('href', '/admin/jobs')
})

test('a library list that fails to load is an error, not an empty Home', async () => {
  asAdmin = true
  noTitles = true
  libraries = 'error'
  await home()
  expect(await screen.findByText("Couldn't load the libraries")).toBeInTheDocument()
  expect(screen.queryByText('Add your first library')).not.toBeInTheDocument()
})
