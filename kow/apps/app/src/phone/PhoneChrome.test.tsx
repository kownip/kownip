import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router'
import { AuthProvider, PhoneBarActions } from '@kow/shared'
import { LoungeWidget } from '../lounge/LoungeWidget'
import { PhoneChrome, currentTab } from './PhoneChrome'
import { MorePage, moreGroups } from './MorePage'

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200 })
let admin = false
let phone = true

beforeEach(() => {
  admin = false
  phone = true
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: phone && query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL) => {
    const path = String(url)
    if (path.includes('/server/info') || path.includes('/info')) return json({ name: 'Den', signin: { methods: ['password'] } })
    if (path.includes('/lounges')) return json({ items: [] })
    return json({ id: 'u2', username: 'bo', display_name: 'Bo', is_admin: admin })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

function Where() {
  const { pathname, search } = useLocation()
  return <output data-testid="where">{pathname + search}</output>
}
const where = () => screen.getByTestId('where').textContent

function mount(at: string, page = <PhoneChrome hidden={false} />) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={[at]}>
          <PhoneBarActions.Provider value={<LoungeWidget />}><Routes><Route path="*" element={page} /></Routes></PhoneBarActions.Provider>
          <Where />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test.each([
  ['/', 'home'], ['/library', 'library'], ['/library/l1', 'library'], ['/more', 'more'], ['/preferences', 'more'],
  ['/preferences/player', 'more'], ['/title/t1', null], ['/search', null], ['/libraryx', null],
])('the tab for %s is %s', (path, tab) => {
  expect(currentTab(path)).toBe(tab)
})

test('the strip has Home, Library and More, and marks the current one', () => {
  mount('/library/l1')
  const tabs = within(screen.getByRole('navigation', { name: 'Main' })).getAllByRole('link')
  expect(tabs.map((t) => t.textContent)).toEqual(['Home', 'Library', 'More'])
  expect(screen.getByRole('link', { name: 'Library' })).toHaveAttribute('aria-current', 'page')
  expect(screen.getByRole('link', { name: 'Home' })).not.toHaveAttribute('aria-current')
})

test('on a preferences page More is marked', () => {
  mount('/preferences/general')
  expect(screen.getByRole('link', { name: 'More' })).toHaveAttribute('aria-current', 'page')
})

test('the top bar has the mark, a search field and the Lounge button, and no avatar', () => {
  mount('/')
  const bar = screen.getByRole('banner')
  expect(within(bar).getByRole('link', { name: 'kownip home' })).toBeInTheDocument()
  expect(within(bar).getByRole('button', { name: 'Search' })).toBeInTheDocument()
  expect(within(bar).getByRole('button', { name: 'Lounge Rooms' })).toBeInTheDocument()
  expect(within(bar).queryByRole('button', { name: 'Account menu' })).toBeNull()
})

test('the top bar search opens Search, where it is the live search field', async () => {
  mount('/')
  fireEvent.click(screen.getByRole('button', { name: 'Search' }))
  await waitFor(() => expect(where()).toBe('/search'))
  const field = await screen.findByRole('searchbox', { name: 'Search' })
  await waitFor(() => expect(field).toHaveFocus())
  fireEvent.change(field, { target: { value: 'dune' } })
  fireEvent.submit(field.closest('form')!)
  expect(where()).toBe('/search?q=dune')
})

test('nothing is drawn above phone width', () => {
  phone = false
  mount('/')
  expect(screen.queryByRole('navigation', { name: 'Main' })).toBeNull()
  expect(screen.queryByRole('banner')).toBeNull()
})

/* ---- More ---- */

const labels = (isAdmin: boolean) => moreGroups({ admin: isAdmin, go: vi.fn(), openSystem: vi.fn(), openLounge: vi.fn(), signOut: vi.fn() })
  .map((g) => [g.label, g.items.map((i) => i.label)])

test('More for a plain user: the preference pages, Lounge Rooms and Sign out; no System and no keyboard items', () => {
  expect(labels(false)).toEqual([
    ['Preferences', ['General', 'Appearance', 'Player', 'Shortcuts and Pins', 'Sign-in & security']],
    ['Watch together', ['Lounge Rooms']],
    ['Account', ['Sign out']],
  ])
})

test('More for an admin adds System, before Lounge Rooms', () => {
  expect(labels(true).map(([group]) => group)).toEqual(['Preferences', 'Server', 'Watch together', 'Account'])
  expect(labels(true)[1]).toEqual(['Server', ['System']])
})

test('the More screen shows the person and signs out from its last row', async () => {
  admin = true
  mount('/more', <MorePage />)
  expect(await screen.findByText('Bo')).toBeInTheDocument()
  expect(await screen.findByText('@bo · Admin')).toBeInTheDocument()
  const signOut = screen.getByRole('button', { name: 'Sign out' })
  expect(signOut).toHaveAttribute('data-tone', 'danger')
  fireEvent.click(signOut)
  await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([url, init]) => String(url).includes('/auth/logout') && init?.method === 'POST')).toBe(true))
})

test('#/more on a wide screen goes to Home', () => {
  phone = false
  mount('/more', <MorePage />)
  expect(where()).toBe('/')
})

test('on Search, focus opens the field; its X clears the text and keeps focus, then closes search and goes back', async () => {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/', '/search?q=dune']} initialIndex={1}>
          <Routes><Route path="*" element={<PhoneChrome hidden={false} />} /></Routes>
          <Where />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  vi.spyOn(window.history, 'length', 'get').mockReturnValue(2)
  const bar = screen.getByRole('banner')
  const field = screen.getByRole('searchbox', { name: 'Search' })
  expect(bar).not.toHaveAttribute('data-searching')
  field.focus()
  fireEvent.focus(field)
  expect(bar).toHaveAttribute('data-searching')
  fireEvent.click(within(bar).getByRole('button', { name: 'Clear search' }))
  expect(field).toHaveValue('')
  expect(field).toHaveFocus()
  expect(where()).toBe('/search') // the results are back to the empty state
  expect(within(bar).queryByRole('button', { name: 'Clear search' })).toBeNull()
  const close = within(bar).getByRole('button', { name: 'Close search' })
  fireEvent.click(close)
  await waitFor(() => expect(where()).toBe('/'))
  expect(screen.getByRole('banner')).not.toHaveAttribute('data-searching')
})

test('the X is hidden while the field is closed and empty', () => {
  mount('/search')
  expect(screen.queryByRole('button', { name: /search$/ , hidden: false })).toBeNull()
})

test('More → Lounge Rooms opens the Lounge Rooms page', async () => {
  mount('/more', <MorePage />)
  // The row in the More list (the top bar's Lounge button has the same name).
  fireEvent.click(within(await screen.findByRole('main')).getByRole('button', { name: 'Lounge Rooms' }))
  await waitFor(() => expect(where()).toBe('/lounge'))
})

function mountSearchFrom(home: string, search: string) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={[home, search]} initialIndex={1}>
          <Routes><Route path="*" element={<PhoneChrome hidden={false} />} /></Routes>
          <Where />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  vi.spyOn(window.history, 'length', 'get').mockReturnValue(2)
}

test('a tap outside the empty field cancels search and goes back', async () => {
  mountSearchFrom('/library', '/search')
  const field = screen.getByRole('searchbox', { name: 'Search' })
  field.focus()
  fireEvent.focus(field)
  expect(screen.getByRole('banner')).toHaveAttribute('data-searching')
  fireEvent.blur(field)
  await waitFor(() => expect(where()).toBe('/library'))
})

test('leaving the field with text keeps the text and the open field', () => {
  mountSearchFrom('/library', '/search')
  const field = screen.getByRole('searchbox', { name: 'Search' })
  field.focus()
  fireEvent.focus(field)
  fireEvent.change(field, { target: { value: 'dune' } })
  fireEvent.blur(field)
  expect(where()).toBe('/search')
  expect(field).toHaveValue('dune')
  expect(screen.getByRole('banner')).toHaveAttribute('data-searching')
})
