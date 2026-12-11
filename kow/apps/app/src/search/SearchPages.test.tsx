import { afterEach, describe, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { DiscoverPage, SearchPage } from './SearchPages'

afterEach(() => {
  cleanup()
  localStorage.clear()
  vi.unstubAllGlobals()
})

type Hit = { id: string; kind: string; title: string; poster_url?: string }

/** The record moss keeps for a title the providers returned, with no library item. */
const stored = (hit: Hit) => ({
  id: hit.id, kind: hit.kind, provider: 'tmdb', provider_id: hit.id, title: hit.title, poster_url: hit.poster_url,
  genres: [], keywords: [], production_companies: [], networks: [], detailed: false, fetched_at: '2026-01-01T00:00:00Z',
  aliases: [], library_items: [],
})

/** A fake moss. moss stores what the providers return, so a title from the online search also has a metadata record. */
function serve(online: () => Response, catalogItems: object[] = [], acquisition = true) {
  let found: Hit[] = []
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/api/v1/search/online')) {
      const answer = online()
      if (answer.ok) found = ((await answer.clone().json()) as { items: Hit[] }).items
      return answer
    }
    const metadata = /\/api\/v1\/metadata\/([^/?]+)$/.exec(url)
    if (metadata) {
      const hit = found.find((h) => h.id === decodeURIComponent(metadata[1]!))
      if (hit) return new Response(JSON.stringify(stored(hit)), { status: 200, headers: { 'Content-Type': 'application/json' } })
      return new Response(JSON.stringify({ error: { code: 'not_found', message: 'no' } }), { status: 404 })
    }
    if (url.includes('/api/v1/search?')) {
      // No catalog item is in a library, so a library filter matches nothing.
      const items = new URL(url, 'http://moss').searchParams.has('library_id') ? [] : catalogItems
      return new Response(JSON.stringify({ items }), { status: 200, headers: { 'Content-Type': 'application/json' } })
    }
    if (url.endsWith('/api/v1/libraries')) {
      return new Response(JSON.stringify({ items: [{ id: 'l', name: 'Films' }] }), { status: 200, headers: { 'Content-Type': 'application/json' } })
    }
    if (url.endsWith('/api/v1/server')) return new Response(JSON.stringify({ name: '', acquisition }), { status: 200 })
    if (url.includes('/api/v1/requests')) return new Response(JSON.stringify({ items: [] }), { status: 200 })
    if (url.includes('/api/v1/auth/me')) {
      return new Response(JSON.stringify({ id: 'u', username: 'bob', display_name: '', is_admin: false }), { status: 200 })
    }
    return new Response('{}', { status: 200 })
  }))
}

function page(q: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={client}>
      <AuthProvider>
        <MemoryRouter initialEntries={[`/search?q=${q}`]}>
          <ToastProvider>
            <Routes><Route path="search" element={<SearchPage />} /></Routes>
          </ToastProvider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test('online results show whether a title is in a library', async () => {
  serve(() => new Response(JSON.stringify({
    items: [
      { kind: 'movie', id: 'd1', title: 'Dune: Part Two', subtitle: '2024 · Not in your libraries', tier: 'other', matched: 'title', discovery: true, poster_url: 'https://img.example/p.jpg' },
      { kind: 'movie', id: 'm1', title: 'Dune', subtitle: '2021 · Films', tier: 'other', matched: 'title', library_id: 'l', library_name: 'Films' },
    ],
    providers: [{ name: 'tmdb', ok: true, cached: false, results: 2 }],
  }), { status: 200, headers: { 'Content-Type': 'application/json' } }))
  page('dune')
  expect(await screen.findByText('Dune: Part Two')).toBeTruthy()
  expect(screen.getByText('In Films')).toBeTruthy()
  expect(screen.getByText('2024 · Not in your libraries')).toBeTruthy()
  expect(document.querySelector('img.sr-poster')?.getAttribute('src')).toBe('https://img.example/p.jpg')
})

test('a rate limit is explained with its wait', async () => {
  serve(() => new Response(JSON.stringify({ error: { code: 'rate_limited', message: 'slow down' } }),
    { status: 429, headers: { 'Content-Type': 'application/json', 'Retry-After': '42' } }))
  page('dune')
  expect(await screen.findByText('Too many online searches. Try again in 42 seconds.')).toBeTruthy()
})

test('full search includes catalog and online results without duplicates', async () => {
  const hit = { kind: 'movie', id: 'd1', title: 'Dune', subtitle: '2021', discovery: true }
  serve(() => new Response(JSON.stringify({ items: [hit, { ...hit, id: 'd2', title: 'Dune: Part Two' }], providers: [] }),
    { status: 200, headers: { 'Content-Type': 'application/json' } }), [hit])
  page('dune')
  expect(await screen.findByText('Dune: Part Two')).toBeTruthy()
  expect(screen.getAllByText('Dune')).toHaveLength(1)
})

const json = (body: object) => new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })

/** The panel whose heading is `title`. */
function section(title: string): HTMLElement {
  const heading = screen.getByRole('heading', { name: title })
  const panel = heading.closest('section') ?? heading.parentElement?.parentElement
  if (!panel) throw new Error(`no panel for ${title}`)
  return panel as HTMLElement
}

test('results from the catalog and online are split by whether a library holds the title', async () => {
  const owned = { kind: 'movie', id: 'm1', title: 'Dune', subtitle: '2021 · Films', library_id: 'l', library_name: 'Films' }
  const stored = { kind: 'movie', id: 'd1', title: 'Dune (1984)', subtitle: '1984', discovery: true }
  serve(() => json({
    items: [{ kind: 'movie', id: 'd2', title: 'Dune: Part Two', subtitle: '2024', discovery: true }, owned, stored],
    providers: [{ name: 'tmdb', ok: true, cached: false, results: 3 }],
  }), [owned, stored])
  page('dune')
  expect(await screen.findByText('Dune: Part Two')).toBeTruthy()
  const mine = section('In your library')
  const other = section('Not in your library')
  expect(mine.textContent).toContain('Dune')
  expect(mine.textContent).not.toContain('Part Two')
  expect(other.textContent).toContain('Dune: Part Two')
  expect(other.textContent).toContain('Dune (1984)')
  expect(other.textContent).not.toContain('In Films')
  expect(screen.queryByRole('heading', { name: /Online results|Catalog results/ })).toBeNull()
})

test('a retried online search says which query found the results', async () => {
  serve(() => json({
    items: [{ kind: 'series', id: 's1', title: 'That Time I Got Reincarnated as a Slime', subtitle: '2018', discovery: true }],
    providers: [{ name: 'tmdb', ok: true, cached: false, results: 1 }],
    retried_query: 'Time Reincarnated as Slime',
  }))
  page('That%20Time%20I%20Was%20Reincarnated%20as%20a%20Slime')
  expect(await screen.findByText('No title matched “That Time I Was Reincarnated as a Slime” online. Showing results for “Time Reincarnated as Slime”.')).toBeTruthy()
})

test('a search that was not retried shows no "showing results for" label', async () => {
  serve(() => json({ items: [{ kind: 'movie', id: 'd1', title: 'Dune', subtitle: '2021', discovery: true }], providers: [] }))
  page('dune')
  expect(await screen.findByText('Dune')).toBeTruthy()
  expect(screen.queryByText(/Showing results for/)).toBeNull()
})

test('the view toggle shows results as cards and remembers the choice', async () => {
  serve(() => json({
    items: [{ kind: 'movie', id: 'd2', title: 'Dune: Part Two', subtitle: '2024', discovery: true, poster_url: 'https://img.example/p.jpg' }],
    providers: [],
  }))
  page('dune')
  expect(await screen.findByText('Dune: Part Two')).toBeTruthy()
  const list = screen.getByRole<HTMLInputElement>('radio', { name: 'List' })
  const cards = screen.getByRole<HTMLInputElement>('radio', { name: 'Cards' })
  expect(list.checked).toBe(true)
  fireEvent.click(cards)
  expect(cards.checked).toBe(true)
  const grid = screen.getByRole('list', { name: 'Not in your library' })
  // A title no library holds is a button that opens the quick info card.
  const card = grid.querySelector<HTMLButtonElement>('button.poster-link')
  expect(card).toBeTruthy()
  fireEvent.click(card!)
  expect(await screen.findByRole('dialog', { name: 'Dune: Part Two' })).toBeTruthy()
  expect(grid.querySelector('img')?.getAttribute('src')).toBe('https://img.example/p.jpg')
  expect(localStorage.getItem('kow.search.view')).toContain('cards')
})

test('a hit that matched outside its title shows the excerpt that matched', async () => {
  const episode = {
    kind: 'episode', id: 'e1', title: 'Hidden Inventory', subtitle: 'JUJUTSU KAISEN · S02E01', library_id: 'l', library_name: 'Anime',
    parent: { id: 's1', title: 'JUJUTSU KAISEN' }, matched: 'overview',
    snippet: [{ text: '…The ', match: false }, { text: 'jujutsu', match: true }, { text: ' sorcerers…', match: false }],
  }
  serve(() => json({ items: [], providers: [] }), [episode])
  page('jujutsu')
  expect(await screen.findByText('Hidden Inventory')).toBeTruthy()
  const mark = document.querySelector('.sr-snippet mark')
  expect(mark?.textContent).toBe('jujutsu')
  expect(mark?.parentElement?.textContent).toBe('…The jujutsu sorcerers…')
})

describe('a filter that turns online search off', () => {
  /** The page for "dune" after its online answer showed: one title in Films and one title no library holds. */
  async function afterOnlineAnswer() {
    serve(() => json({
      items: [
        { kind: 'movie', id: 'm1', title: 'Dune', subtitle: '2021 · Films', library_id: 'l', library_name: 'Films' },
        { kind: 'movie', id: 'd2', title: 'Dune: Part Two', subtitle: '2024', discovery: true },
      ],
      providers: [{ name: 'tmdb', ok: true, cached: false, results: 2 }],
    }))
    page('dune')
    expect(await screen.findByText('Dune: Part Two')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Advanced' }))
  }

  test('a chosen library shows only that library\'s matches and no online results', async () => {
    await afterOnlineAnswer()
    const select = screen.getByRole<HTMLSelectElement>('combobox')
    await screen.findByRole('option', { name: 'Films' })
    fireEvent.change(select, { target: { value: 'l' } })
    expect(await screen.findByText('No library has a match.')).toBeTruthy()
    expect(screen.queryByRole('heading', { name: 'Not in your library' })).toBeNull()
    expect(screen.queryByText('Dune: Part Two')).toBeNull()
    expect(screen.queryByText('In Films')).toBeNull()
  })

  test('ticking only Episodes leaves out online results', async () => {
    await afterOnlineAnswer()
    fireEvent.click(screen.getByRole('checkbox', { name: 'Episodes' }))
    expect(await screen.findByText('No library has a match.')).toBeTruthy()
    expect(screen.queryByRole('heading', { name: 'Not in your library' })).toBeNull()
    expect(screen.queryByText('Dune: Part Two')).toBeNull()
    expect(screen.queryByText('In Films')).toBeNull()
  })
})

/** The page at `path`, with moss answering empty lists. */
function renderSearch(path: string) {
  serve(() => new Response(JSON.stringify({ items: [], providers: [] }), { status: 200 }))
  return page(path.replace(/^\/search\?q=/, ''))
}

describe('at phone width', () => {
  const phoneWidth = (on: boolean) => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: on && query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))

  test('there is no List/Cards switch and the list shows even when Cards is saved; the saved choice stays', () => {
    localStorage.setItem('kow.search.view', JSON.stringify('cards'))
    phoneWidth(true)
    renderSearch('/search?q=dune')
    expect(screen.queryByRole('radiogroup', { name: 'Show results as' })).toBeNull()
    expect(screen.queryByRole('group', { name: 'Show results as' })).toBeNull()
    expect(localStorage.getItem('kow.search.view')).toBe(JSON.stringify('cards'))
  })

  test('the gear opens Advanced search in a bottom sheet, and has a dot while a filter is set', async () => {
    phoneWidth(true)
    renderSearch('/search?q=dune&kind=movie')
    expect(screen.queryByRole('button', { name: 'Advanced' })).toBeNull()
    const gear = screen.getByRole('button', { name: 'Advanced search' })
    expect(gear.querySelector('.sr-gear-dot')).not.toBeNull()
    expect(screen.queryByRole('dialog')).toBeNull() // not open at the start, though a filter is set
    fireEvent.click(gear)
    const sheet = await screen.findByRole('dialog', { name: 'Advanced search' })
    expect(within(sheet).getByRole('checkbox', { name: 'Movies' })).toBeChecked()
  })

  test('a wide screen keeps the Advanced button and the switch', () => {
    phoneWidth(false)
    renderSearch('/search?q=dune')
    expect(screen.getByRole('button', { name: 'Advanced' })).toBeInTheDocument()
    expect(screen.queryByRole('button', { name: 'Advanced search' })).toBeNull()
  })
})

test('the page of a title no library holds asks for its cover at the width it is drawn', async () => {
  vi.stubGlobal('devicePixelRatio', 3)
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/api/v1/metadata/d1')) return new Response(JSON.stringify(stored({ id: 'd1', kind: 'movie', title: 'Dune', poster_url: '/images/movies/d1/poster' })), { status: 200 })
    if (url.includes('/api/v1/auth/me')) return new Response(JSON.stringify({ id: 'u', username: 'bob', display_name: '', is_admin: false }), { status: 200 })
    return new Response('{}', { status: 200 })
  }))
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/discover/d1']}>
          <ToastProvider><Routes><Route path="discover/:id" element={<DiscoverPage />} /></Routes></ToastProvider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  const cover = await waitFor(() => { const img = document.querySelector('img.sr-cover'); if (!img) throw new Error('no cover yet'); return img })
  expect(cover.getAttribute('src')).toBe('/images/movies/d1/poster?w=640') // 160px at 3 times
})

test('a film that no library holds can be requested', async () => {
  serve(() => json({
    items: [{ kind: 'movie', id: 'd1', title: 'Dune: Part Two', subtitle: '2024', tier: 'other', matched: 'title', discovery: true }],
    providers: [{ name: 'tmdb', ok: true, cached: false, results: 1 }],
  }))
  page('dune')
  fireEvent.click(await screen.findByText('Dune: Part Two'))
  const card = within(await screen.findByRole('dialog'))
  expect(await card.findByText(/^Not in your library\./)).toBeInTheDocument()
  await waitFor(() => expect(card.getByRole('button', { name: 'Quick request' })).toBeEnabled())
})

describe('without acquisition', () => {
  const owned = { kind: 'movie', id: 'm1', title: 'Dune', subtitle: '2021 · Films', library_id: 'l', library_name: 'Films' }

  test('search shows only what the libraries hold, and does not search online', async () => {
    serve(() => json({ items: [], providers: [] }), [owned], false)
    page('dune&year=2021')
    const mine = within((await screen.findByRole('heading', { name: 'In your library' })).closest('section')!)
    expect(mine.getByText('In Films')).toBeInTheDocument()
    expect(screen.queryByRole('heading', { name: 'Not in your library' })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Advanced' }))
    expect(await screen.findByRole('combobox')).toBeInTheDocument()
    expect(screen.queryByText('Year')).toBeNull()
    expect(screen.queryByText(/online/i)).toBeNull()
    expect(vi.mocked(fetch).mock.calls.map(([url]) => String(url)).filter((url) => /online|\/requests/.test(url))).toEqual([])
  })

  test('an old link to a title that no library holds opens Home', async () => {
    serve(() => json({ items: [], providers: [] }), [], false)
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <AuthProvider>
          <MemoryRouter initialEntries={['/discover/d1']}>
            <ToastProvider><Routes><Route path="discover/:id" element={<DiscoverPage />} /><Route path="/" element={<p>The home page</p>} /></Routes></ToastProvider>
          </MemoryRouter>
        </AuthProvider>
      </QueryClientProvider>,
    )
    expect(await screen.findByText('The home page')).toBeInTheDocument()
  })
})
