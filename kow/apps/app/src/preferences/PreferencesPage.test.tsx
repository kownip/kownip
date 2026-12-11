import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider, applyLook } from '@kow/shared'
import { PreferencesPage } from './PreferencesPage'

beforeEach(() => {
  localStorage.clear()
  applyLook()
})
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

test('Layout has Home, Library and Title tabs, Appearance has Theme and Effects tabs, and Player is its own page', () => {
  renderAt('/preferences/layout')
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Home', 'Library', 'Title'])
  cleanup()
  renderAt('/preferences/appearance')
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Theme', 'Effects'])
  expect(screen.getAllByText('Color scheme').length).toBeGreaterThan(0)
  expect(screen.getAllByRole('link', { name: 'Player' }).length).toBeGreaterThan(0)
})

test('Effects: reduce transparency applies and is kept in this browser; planned effects are disabled', () => {
  renderAt('/preferences/appearance?tab=effects')
  const group = screen.getByRole('radiogroup', { name: 'Reduce transparency' })
  fireEvent.click(within(group).getByRole('radio', { name: 'On' }))
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBe('on')
  expect(localStorage.getItem('kow-look')).toBe('{"theme":"glass","reduceTransparency":"on"}')
  const motion = screen.getByRole('radiogroup', { name: 'Reduce motion' })
  expect(within(motion).getByRole('radio', { name: 'On' })).toBeDisabled()
  expect(screen.getAllByText('Coming soon').length).toBeGreaterThan(0)
})

test('Player has Video, Audio and Subtitles tabs', () => {
  renderAt('/preferences/player')
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Video', 'Audio', 'Subtitles'])
})

test('Player Video shows Controls as a section of its own', () => {
  renderAt('/preferences/player')
  const controls = screen.getByRole('heading', { level: 2, name: 'Controls' }).closest('section')!
  expect(within(controls).getByText('Button style')).toBeInTheDocument()
  expect(within(controls).queryByText('Picture fit')).not.toBeInTheDocument()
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
  renderAt('/preferences/layout')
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
  for (const name of ['Layout', 'Appearance', 'General', 'Player', 'Lounge Rooms', 'Sign-in & security']) {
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
  expect(screen.getByRole('button', { name: 'Long swipe left: Search (administrators)' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Short swipe left: Mark watched or unwatched' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Nothing' }))
  await waitFor(() => expect(JSON.parse(localStorage.getItem('kow-swipe-actions')!)['left-short']).toBe('none'))
  expect(screen.getByRole('button', { name: 'Short swipe left: Nothing' })).toBeInTheDocument()
})

test('General: each side has a preview that names what its swipes do, follows the choices and can be paused', async () => {
  renderAt('/preferences/general')
  const group = (title: string) => screen.getByRole('heading', { level: 3, name: title }).closest('div')!
  const says = (title: string) => within(group(title)).getAllByRole('definition').map((d) => d.textContent)
  expect(says('Swipe right')).toEqual(['Resume', 'From start'])
  // Search is only for administrators, and nobody is signed in here.
  expect(says('Swipe left')).toEqual(['Watched', 'Nothing (administrators only)'])
  fireEvent.click(screen.getByRole('button', { name: 'Long swipe right: Play from beginning' }))
  fireEvent.click(await screen.findByRole('menuitemradio', { name: 'Nothing' }))
  await waitFor(() => expect(says('Swipe right')).toEqual(['Resume', 'Resume, as the short swipe']))
  const toggle = within(group('Swipe right')).getByRole('button', { name: /the swipe right preview/ })
  const before = toggle.getAttribute('aria-label')
  fireEvent.click(toggle)
  expect(toggle.getAttribute('aria-label')).not.toBe(before)
})

test('Lounge Rooms is its own page: General has no switch for it, /preferences/lounge does', async () => {
  const { unmount } = renderAt('/preferences/general')
  expect(await screen.findByRole('heading', { name: 'Swipe actions' })).toBeInTheDocument()
  expect(screen.queryByRole('switch', { name: 'Lounge Rooms' })).toBeNull()
  unmount()
  renderAt('/preferences/lounge')
  expect(await screen.findByRole('switch', { name: 'Lounge Rooms' })).toBeInTheDocument()
})
