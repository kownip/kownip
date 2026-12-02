import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { loungePlace, setLoungeEnabled } from '../lounge/enabled'
import { PreferencesPage } from './PreferencesPage'

beforeEach(() => localStorage.clear())
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

const renderAt = (path: string) => render(
  <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <AuthProvider>
      <MemoryRouter initialEntries={[path]}>
        <Routes><Route path="/preferences/:section" element={<ToastProvider><PreferencesPage /></ToastProvider>} /></Routes>
      </MemoryRouter>
    </AuthProvider>
  </QueryClientProvider>,
)

test('Appearance has Layout and Theme tabs, Layout has General, Home, Library and Title sub tabs, and Player is its own page', () => {
  renderAt('/preferences/appearance')
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Layout', 'Theme', 'General', 'Home', 'Library', 'Title'])
  expect(screen.getAllByRole('link', { name: 'Player' }).length).toBeGreaterThan(0)
})

test('Player has Video, Audio and Subtitles tabs', () => {
  renderAt('/preferences/player')
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Video', 'Audio', 'Subtitles'])
})

test('settings arrows move tab focus without selecting and left reaches the current rail item', () => {
  vi.spyOn(HTMLElement.prototype, 'getClientRects').mockReturnValue([{}] as unknown as DOMRectList)
  renderAt('/preferences/player')
  const video = screen.getByRole('tab', { name: 'Video' })
  const audio = screen.getByRole('tab', { name: 'Audio' })
  video.focus()
  fireEvent.keyDown(video, { key: 'ArrowRight' })
  expect(audio).toHaveFocus()
  expect(video).toHaveAttribute('aria-selected', 'true')
  expect(audio).toHaveAttribute('aria-selected', 'false')
  fireEvent.keyDown(audio, { key: 'ArrowLeft' })
  expect(video).toHaveFocus()
  fireEvent.keyDown(video, { key: 'ArrowLeft' })
  expect(within(screen.getByRole('navigation', { name: 'Main' })).getByRole('link', { name: 'Player' })).toHaveFocus()
  fireEvent.click(audio)
  expect(audio).toHaveAttribute('aria-selected', 'true')
  vi.restoreAllMocks()
})

test('planned settings are disabled and marked Coming soon; poster size works', () => {
  renderAt('/preferences/appearance')
  fireEvent.click(screen.getByRole('tab', { name: 'Library' }))
  expect(screen.getAllByText('Coming soon').length).toBeGreaterThan(0)
  expect(screen.getByRole('radio', { name: 'Square' })).toBeDisabled()
  fireEvent.click(screen.getByRole('tab', { name: 'Home' }))
  expect(screen.getByRole('switch', { name: 'Just added' })).toBeDisabled()
  const large = screen.getByRole('radio', { name: 'Large' })
  expect(large).toBeEnabled()
  fireEvent.click(large)
  expect(localStorage.getItem('kow-card-size')).toBe('large')
  fireEvent.click(screen.getByRole('radio', { name: 'X-Large' }))
  expect(localStorage.getItem('kow-card-size')).toBe('x-large')
})

test('a description names its choices in bold', () => {
  renderAt('/preferences/player')
  fireEvent.click(screen.getByRole('tab', { name: 'Subtitles' }))
  expect(screen.getAllByText('When needed').some((el) => el.tagName === 'STRONG')).toBe(true)
})

test('subtitle design edits are a draft until Save writes them', () => {
  renderAt('/preferences/player')
  fireEvent.click(screen.getByRole('tab', { name: 'Subtitles' }))
  fireEvent.click(screen.getByRole('button', { name: 'Preview & edit' }))
  const save = screen.getByRole('button', { name: 'Save' })
  expect(save).toBeDisabled()
  fireEvent.click(screen.getByRole('button', { name: /^Style:/ }))
  fireEvent.click(screen.getByRole('menuitemradio', { name: 'Fansub' }))
  expect(localStorage.getItem('kow-subtitle-style')).toBeNull()
  expect(save).toBeEnabled()
  fireEvent.click(save)
  expect(JSON.parse(localStorage.getItem('kow-subtitle-style')!).preset).toBe('fansub')
  expect(screen.getByRole('status')).toHaveTextContent('Subtitle style saved')
  expect(screen.getByRole('button', { name: 'Saved' })).toBeDisabled()
})

test('the open tab is kept in the address, so a refresh stays on it', () => {
  const view = renderAt('/preferences/player')
  fireEvent.click(screen.getByRole('tab', { name: 'Subtitles' }))
  expect(screen.getByRole('tab', { name: 'Subtitles' })).toHaveAttribute('aria-selected', 'true')
  view.unmount()
  renderAt('/preferences/player?tab=subtitles') // what the address says after the click, as a refresh would load it
  expect(screen.getByRole('tab', { name: 'Subtitles' })).toHaveAttribute('aria-selected', 'true')
})

test('the side rail names are in Title Case', () => {
  renderAt('/preferences/appearance')
  for (const name of ['Appearance', 'General', 'Player', 'Shortcuts and Pins', 'Sign-in & security']) {
    expect(screen.getAllByRole('link', { name }).length).toBeGreaterThan(0)
  }
})

const signIn = (is_admin: boolean) =>
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ id: 'u', username: 'u', display_name: 'U', is_admin }), { status: 200 })))

test('the side rail has only the way back to the app and the preference sections, even for an admin', async () => {
  signIn(true)
  renderAt('/preferences/appearance')
  await screen.findByRole('button', { name: 'Account menu' })
  const labels = within(screen.getByRole('navigation', { name: 'Main' })).getAllByRole('link').map((a) => a.getAttribute('aria-label'))
  expect(labels[0]).toBe('Back to Home')
  expect(labels).not.toContain('System')
  expect(labels).not.toContain('Administration')
})

test('the removed keyboard preferences route redirects to Appearance', () => {
  renderAt('/preferences/keyboard')
  expect(screen.getByRole('heading', { name: 'Appearance' })).toBeInTheDocument()
  expect(screen.queryByRole('link', { name: 'Keyboard Shortcuts' })).not.toBeInTheDocument()
})


test('General saves and restores keyboard tips across devices', async () => {
  let held: Record<string, unknown> = { version: 1, scheme: 'ocean' }
  const puts: unknown[] = []
  vi.stubGlobal('fetch', vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
    if (String(url).includes('/me/preferences/appearance')) {
      if (init?.method === 'PUT') { const body = JSON.parse(String(init.body)); puts.push(body); held = body.value }
      return new Response(JSON.stringify({ value: held }), { status: 200 })
    }
    return new Response(JSON.stringify({ id: 'u', username: 'u', display_name: 'U', is_admin: false }), { status: 200 })
  }))
  renderAt('/preferences/general')
  const toggle = await screen.findByRole('switch', { name: 'Show keyboard tips' })
  await waitFor(() => expect(toggle).toBeEnabled())
  expect(toggle).toHaveAttribute('aria-checked', 'true')
  const preview = screen.getByRole('button', { name: 'Preview keyboard tip' })
  const onPreview = vi.fn()
  document.addEventListener('kow:preview-keyboard-tip', onPreview, { once: true })
  fireEvent.click(preview)
  expect(onPreview).toHaveBeenCalledOnce()
  fireEvent.click(toggle)
  await waitFor(() => expect(puts).toContainEqual({ value: { version: 1, scheme: 'ocean', keyboardTipsDisabled: true } }))
  await waitFor(() => expect(toggle).toHaveAttribute('aria-checked', 'false'))
  expect(screen.getByRole('button', { name: 'Preview keyboard tip' })).toBeEnabled()
  fireEvent.click(toggle)
  await waitFor(() => expect(puts).toContainEqual({ value: { version: 1, scheme: 'ocean', keyboardTipsDisabled: false } }))
})

test('a link from search opens the tab and points a Spotlight at the named row', async () => {
  Element.prototype.scrollIntoView = vi.fn()
  renderAt('/preferences/player?tab=audio&setting=audio-lang')
  const spot = await screen.findByRole('dialog', { name: 'Setting: Preferred language' })
  expect(spot.textContent).toContain('audio language to prefer')
  expect(document.querySelector('[data-setting="audio-lang"][data-spot-target]')).toBeTruthy()
  expect(spot.querySelector('.spot-ring')).toBeNull()
})

test('General: the swipe actions show their defaults and a choice is saved on this device', async () => {
  renderAt('/preferences/general')
  expect(screen.getByRole('heading', { name: 'Swipe actions' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Short swipe right: Play or resume' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Long swipe left: Automatic Search (administrators)' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Short swipe left: Mark watched or unwatched' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Nothing' }))
  await waitFor(() => expect(JSON.parse(localStorage.getItem('kow-swipe-actions')!)['left-short']).toBe('none'))
  expect(screen.getByRole('button', { name: 'Short swipe left: Nothing' })).toBeInTheDocument()
})

const phoneWidth = (phone: boolean) => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: phone && query.includes('max-width: 760px'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
const me = () => vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ id: 7, username: 'u', display_name: 'U', is_admin: false }), { status: 200 })))

test('General on a phone with Lounge Rooms on: the Placement row shows, and Top bar is stored', async () => {
  phoneWidth(true)
  me()
  renderAt('/preferences/general')
  const bar = await screen.findByRole('radio', { name: 'Top bar' })
  await waitFor(() => expect(bar).toBeEnabled())
  expect(screen.getByRole('radio', { name: 'Bottom bar' })).toBeChecked()
  fireEvent.click(bar)
  await waitFor(() => expect(loungePlace('7')).toBe('top'))
  expect(screen.getByRole('radio', { name: 'Top bar' })).toBeChecked()
})

test('General: no Placement row with Lounge Rooms off, or at desktop width', async () => {
  me()
  phoneWidth(true)
  setLoungeEnabled('7', false)
  renderAt('/preferences/general')
  await screen.findByRole('switch', { name: 'Lounge Rooms' })
  expect(screen.queryByRole('radio', { name: 'Top bar' })).toBeNull()
  cleanup()
  setLoungeEnabled('7', true)
  phoneWidth(false)
  renderAt('/preferences/general')
  await screen.findByRole('switch', { name: 'Lounge Rooms' })
  expect(screen.queryByRole('radio', { name: 'Top bar' })).toBeNull()
})
