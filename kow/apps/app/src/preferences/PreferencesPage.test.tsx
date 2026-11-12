import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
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

test('Appearance has Layout and Theme tabs, Layout has General, Home, Library and Title sub tabs, and Playback is its own page', () => {
  renderAt('/preferences/appearance')
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Layout', 'Theme', 'General', 'Home', 'Library', 'Title'])
  expect(screen.getAllByRole('link', { name: 'Playback' }).length).toBeGreaterThan(0)
})

test('Playback has Video, Audio and Subtitles tabs', () => {
  renderAt('/preferences/playback')
  expect(screen.getAllByRole('tab').map((t) => t.textContent)).toEqual(['Video', 'Audio', 'Subtitles'])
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
  renderAt('/preferences/playback')
  fireEvent.click(screen.getByRole('tab', { name: 'Subtitles' }))
  expect(screen.getAllByText('When needed').some((el) => el.tagName === 'STRONG')).toBe(true)
})

test('subtitle design edits are a draft until Save writes them', () => {
  renderAt('/preferences/playback')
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
  const view = renderAt('/preferences/playback')
  fireEvent.click(screen.getByRole('tab', { name: 'Subtitles' }))
  expect(screen.getByRole('tab', { name: 'Subtitles' })).toHaveAttribute('aria-selected', 'true')
  view.unmount()
  renderAt('/preferences/playback?tab=subtitles') // what the address says after the click, as a refresh would load it
  expect(screen.getByRole('tab', { name: 'Subtitles' })).toHaveAttribute('aria-selected', 'true')
})

test('the rail names are in Title Case', () => {
  renderAt('/preferences/appearance')
  for (const name of ['Appearance', 'Playback', 'Shortcuts and Pins', 'Security']) {
    expect(screen.getAllByRole('link', { name }).length).toBeGreaterThan(0)
  }
})

const signIn = (is_admin: boolean) =>
  vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify({ id: 'u', username: 'u', display_name: 'U', is_admin }), { status: 200 })))

test('an admin gets a Administration tab that leads to the admin dashboard', async () => {
  signIn(true)
  renderAt('/preferences/appearance')
  const link = await waitFor(() => screen.getAllByRole('link', { name: 'Administration' })[0]!)
  expect(link).toHaveAttribute('href', '/admin/dashboard')
})

test('a regular user does not get the Administration tab', async () => {
  signIn(false)
  renderAt('/preferences/appearance')
  await screen.findByRole('button', { name: 'Account menu' })
  expect(screen.queryByRole('link', { name: 'Administration' })).not.toBeInTheDocument()
})

test('Administration is the first rail item, in its own section above the preferences', async () => {
  signIn(true)
  renderAt('/preferences/appearance')
  await waitFor(() => screen.getAllByRole('link', { name: 'Administration' }))
  const labels = within(screen.getByRole('navigation', { name: 'Main' })).getAllByRole('link').map((a) => a.getAttribute('aria-label'))
  expect(labels.slice(0, 3)).toEqual(['Back to app', 'Administration', 'Appearance'])
})

test('the removed keyboard preferences route redirects to Appearance', () => {
  renderAt('/preferences/keyboard')
  expect(screen.getByRole('heading', { name: 'Appearance' })).toBeInTheDocument()
  expect(screen.queryByRole('link', { name: 'Keyboard Shortcuts' })).not.toBeInTheDocument()
})
