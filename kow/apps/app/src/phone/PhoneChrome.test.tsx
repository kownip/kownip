import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes, useLocation } from 'react-router'
import { AuthProvider, PhoneBarActions, RequireAuth } from '@kow/shared'
import { setLoungeEnabled, setLoungePlace } from '../lounge/enabled'
import { LoungeContext } from '../lounge/useLounge'
import { makeLounge, makeRoom } from '../lounge/testing'
import { PHONE_BAR_ACTIONS, PhoneChrome, currentTab } from './PhoneChrome'
import { MorePage, MorePreferencesPage, MoreSystemPage, moreGroups, preferenceGroups, systemGroups } from './MorePage'

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200 })
let admin = false
let phone = true

beforeEach(() => {
  localStorage.clear()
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

function mount(at: string, page = <PhoneChrome hidden={false} />, actions = PHONE_BAR_ACTIONS) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={[at]}>
          <PhoneBarActions.Provider value={actions}><Routes><Route path="*" element={page} /></Routes></PhoneBarActions.Provider>
          <Where />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
}

test.each([
  ['/', 'home'], ['/library', 'library'], ['/library/l1', 'library'], ['/more', null], ['/more/preferences', null], ['/preferences', null],
  ['/preferences/player', null], ['/lounge', 'lounge'], ['/lounge/x', 'lounge'], ['/loungex', null], ['/admin/users', null], ['/admin', null], ['/adminx', null], ['/title/t1', null], ['/search', null], ['/libraryx', null],
])('the tab for %s is %s', (path, tab) => {
  expect(currentTab(path)).toBe(tab)
})

test('the strip has Home, Library and Lounge, and marks the current one', async () => {
  mount('/library/l1', <RequireAuth><PhoneChrome hidden={false} /></RequireAuth>)
  const tabs = within(await screen.findByRole('navigation', { name: 'Main' })).getAllByRole('link')
  expect(tabs.map((t) => t.textContent)).toEqual(['Home', 'Library', 'Lounge'])
  expect(screen.getByRole('link', { name: 'Library' })).toHaveAttribute('aria-current', 'page')
  expect(screen.getByRole('link', { name: 'Home' })).not.toHaveAttribute('aria-current')
})

test('there is no More tab, and a preferences page marks no tab', () => {
  mount('/preferences/general')
  expect(screen.queryByRole('link', { name: 'More' })).toBeNull()
  for (const name of ['Home', 'Library']) expect(screen.getByRole('link', { name })).not.toHaveAttribute('aria-current')
})

test('the top bar has the mark, a search field and the account button, and no Lounge button', () => {
  mount('/')
  const bar = screen.getByRole('banner')
  expect(within(bar).getByRole('link', { name: 'kownip home' })).toBeInTheDocument()
  expect(within(bar).getByRole('button', { name: 'Search' })).toBeInTheDocument()
  expect(within(bar).getByRole('button', { name: 'Account' })).toBeInTheDocument()
  expect(within(bar).queryByRole('button', { name: /Lounge/ })).toBeNull()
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

const labels = (isAdmin: boolean) => moreGroups({ admin: isAdmin, openPreferences: vi.fn(), openSystem: vi.fn(), signOut: vi.fn() })
  .map((g) => [g.label, g.items.map((i) => i.label)])

test('More for a plain user: Settings with Preferences alone, then Sign out', () => {
  expect(labels(false)).toEqual([
    ['Settings', ['Preferences']],
    ['Account', ['Sign out']],
  ])
})

test('More for an admin adds System under Preferences', () => {
  expect(labels(true)).toEqual([
    ['Settings', ['Preferences', 'System']],
    ['Account', ['Sign out']],
  ])
})

test('the Preferences screen lists every preference page', () => {
  expect(preferenceGroups(vi.fn()).flatMap((g) => g.items.map((i) => i.label))).toEqual(['General', 'Layout', 'Appearance', 'Player', 'Lounge Rooms', 'Sign-in & security'])
})

test('More has no Lounge Rooms card, and Preferences opens its own screen with Back', async () => {
  mount('/more', <MorePage />)
  expect(await screen.findByRole('button', { name: 'Preferences' })).toBeInTheDocument()
  expect(screen.queryByRole('region', { name: 'Lounge Rooms' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Preferences' }))
  await waitFor(() => expect(where()).toBe('/more/preferences'))
})

test('the Preferences screen goes back to More', async () => {
  mount('/more/preferences', <MorePreferencesPage />)
  expect(await screen.findByRole('heading', { name: 'Preferences' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Back' }))
  await waitFor(() => expect(where()).toBe('/more'))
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

test('the System screen lists every system page in the side rail groups, each opening it in the portal', () => {
  const go = vi.fn()
  const groups = systemGroups(true, go)
  expect(groups.map((g) => g.label)).toEqual(['Media', 'Server', 'Diagnostics'])
  expect(groups.flatMap((g) => g.items.map((i) => i.label))).toEqual(['Dashboard', 'Library', 'Requests', 'Releases', 'Download', 'Users', 'Apps', 'Playback', 'Segments', 'Settings', 'Jobs', 'Issues', 'Logs', 'Developer'])
  const plain = systemGroups(false, go).flatMap((g) => g.items.map((i) => i.label))
  expect(plain).toEqual(['Dashboard', 'Library', 'Users', 'Apps', 'Playback', 'Segments', 'Settings', 'Jobs', 'Issues', 'Logs', 'Developer'])
  groups[2]?.items[0]?.onSelect()
  expect(go).toHaveBeenCalledWith('/admin/jobs')
})

test('for an admin, System on More opens its own screen, which goes back to More', async () => {
  admin = true
  mount('/more', <MorePage />)
  fireEvent.click(await screen.findByRole('button', { name: 'System' }))
  await waitFor(() => expect(where()).toBe('/more/system'))
  cleanup()
  mount('/more/system', <MoreSystemPage />)
  expect(await screen.findByRole('heading', { name: 'System' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Jobs' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Back' }))
  await waitFor(() => expect(where()).toBe('/more'))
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

test('the bar has Home, Library and Lounge in that order, and Lounge opens /lounge marked current', async () => {
  mount('/', <RequireAuth><PhoneChrome hidden={false} /></RequireAuth>)
  const bar = await screen.findByRole('navigation', { name: 'Main' })
  expect(within(bar).getAllByRole('link').map((t) => t.textContent)).toEqual(['Home', 'Library', 'Lounge'])
  fireEvent.click(within(bar).getByRole('link', { name: 'Lounge' }))
  await waitFor(() => expect(where()).toBe('/lounge'))
  expect(within(bar).getByRole('link', { name: 'Lounge' })).toHaveAttribute('aria-current', 'page')
})

test('in a room, the Lounge tab says so', async () => {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/']}>
          <LoungeContext.Provider value={makeLounge({ room: makeRoom() })}>
            <RequireAuth><PhoneChrome hidden={false} /></RequireAuth>
          </LoungeContext.Provider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  expect(await screen.findByRole('link', { name: 'Lounge, in a room' })).toBeInTheDocument()
})

test('with Lounge Rooms off, the bar has only Home and Library and asks moss for no rooms', async () => {
  setLoungeEnabled('u2', false)
  // As in the app: the page draws once the user is known.
  mount('/', <RequireAuth><PhoneChrome hidden={false} /></RequireAuth>)
  const bar = await screen.findByRole('navigation', { name: 'Main' })
  expect(within(bar).getAllByRole('link').map((t) => t.textContent)).toEqual(['Home', 'Library'])
  expect(vi.mocked(fetch).mock.calls.some(([url]) => String(url).includes('/lounges'))).toBe(false)
})

const signedIn = <RequireAuth><PhoneChrome hidden={false} /></RequireAuth>

test('place top: the bottom bar has only Home and Library, and the top bar has Lounge Rooms left of Account', async () => {
  setLoungePlace('u2', 'top')
  mount('/', signedIn)
  const bar = await screen.findByRole('navigation', { name: 'Main' })
  expect(within(bar).getAllByRole('link').map((t) => t.textContent)).toEqual(['Home', 'Library'])
  const buttons = within(screen.getByRole('banner')).getAllByRole('button').map((b) => b.getAttribute('aria-label'))
  expect(buttons.slice(-2)).toEqual(['Lounge Rooms', 'Account'])
})

test('place top: the button opens /lounge and is marked there; tapping it again goes back', async () => {
  setLoungePlace('u2', 'top')
  mount('/', signedIn)
  const button = await screen.findByRole('button', { name: 'Lounge Rooms' })
  expect(button).not.toHaveAttribute('aria-current')
  fireEvent.click(button)
  await waitFor(() => expect(where()).toBe('/lounge'))
  expect(screen.getByRole('button', { name: 'Lounge Rooms' })).toHaveAttribute('aria-current', 'page')
  fireEvent.click(screen.getByRole('button', { name: 'Lounge Rooms' }))
  await waitFor(() => expect(where()).toBe('/'))
})

test('place top: on /lounge the top-left is Back', async () => {
  setLoungePlace('u2', 'top')
  mount('/lounge', <RequireAuth><PhoneChrome hidden={false} onBack={() => undefined} /></RequireAuth>)
  expect(await within(await screen.findByRole('banner')).findByRole('button', { name: /^Back/ })).toBeInTheDocument()
})

test('place top in a room: the button says so', async () => {
  setLoungePlace('u2', 'top')
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/']}>
          <PhoneBarActions.Provider value={PHONE_BAR_ACTIONS}>
            <LoungeContext.Provider value={makeLounge({ room: makeRoom() })}>{signedIn}</LoungeContext.Provider>
          </PhoneBarActions.Provider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  expect(await screen.findByRole('button', { name: 'Lounge Rooms, in a room' })).toBeInTheDocument()
})

test('place bottom: no Lounge button in the top bar', async () => {
  mount('/', signedIn)
  await screen.findByRole('navigation', { name: 'Main' })
  expect(within(screen.getByRole('banner')).queryByRole('button', { name: /Lounge/ })).toBeNull()
})

test.each(['top', 'bottom'] as const)('Lounge Rooms off, place %s: neither the button nor the tab', async (place) => {
  setLoungeEnabled('u2', false)
  setLoungePlace('u2', place)
  mount('/', signedIn)
  const bar = await screen.findByRole('navigation', { name: 'Main' })
  expect(within(bar).getAllByRole('link').map((t) => t.textContent)).toEqual(['Home', 'Library'])
  expect(within(screen.getByRole('banner')).queryByRole('button', { name: /Lounge/ })).toBeNull()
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

test('the avatar in the top bar opens More, where the mark is Back and the avatar stays', async () => {
  mount('/', <PhoneChrome hidden={false} />)
  const bar = screen.getByRole('banner')
  expect(within(bar).queryByRole('button', { name: 'Account menu' })).toBeNull()
  fireEvent.click(within(bar).getByRole('button', { name: 'Account' }))
  await waitFor(() => expect(where()).toBe('/more'))
  cleanup()
  mount('/more', <MorePage />)
  const moreBar = await screen.findByRole('banner')
  expect(within(moreBar).getByRole('button', { name: 'Back' })).toBeInTheDocument()
  expect(within(moreBar).queryByRole('link', { name: 'kownip home' })).toBeNull()
  expect(within(moreBar).getByRole('button', { name: 'Account' })).toHaveAttribute('aria-current', 'page')
  // Without view transitions the avatar closes More by plain navigation (no in-app history, so to Home).
  fireEvent.click(within(moreBar).getByRole('button', { name: 'Account' }))
  await waitFor(() => expect(where()).not.toBe('/more'))
})

test('Back on More always goes Home, even with in-app history', async () => {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/library', '/more/preferences', '/more']} initialIndex={2}>
          <PhoneBarActions.Provider value={PHONE_BAR_ACTIONS}><Routes><Route path="*" element={<MorePage />} /></Routes></PhoneBarActions.Provider>
          <Where />
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  const bar = await screen.findByRole('banner')
  fireEvent.click(within(bar).getByRole('button', { name: 'Back' }))
  await waitFor(() => expect(where()).toBe('/'))
})
