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

test('Effects: reduce transparency and reduce motion apply and are kept in this browser; planned effects are disabled', () => {
  renderAt('/preferences/appearance?tab=effects')
  const group = screen.getByRole('radiogroup', { name: 'Reduce transparency' })
  fireEvent.click(within(group).getByRole('radio', { name: 'On' }))
  expect(document.documentElement.getAttribute('data-reduce-transparency')).toBe('on')
  const motion = screen.getByRole('radiogroup', { name: 'Reduce motion' })
  expect(within(motion).getByRole('radio', { name: 'Follow system' })).toBeChecked()
  fireEvent.click(within(motion).getByRole('radio', { name: 'On' }))
  expect(document.documentElement).toHaveAttribute('data-reduced-motion')
  expect(localStorage.getItem('kow-look')).toBe('{"theme":"glass","reduceTransparency":"on","reduceMotion":"on"}')
  fireEvent.click(within(motion).getByRole('radio', { name: 'Off' }))
  expect(document.documentElement).not.toHaveAttribute('data-reduced-motion')
  const blur = screen.getByRole('radiogroup', { name: 'Blur strength' })
  expect(within(blur).getByRole('radio', { name: 'Low' })).toBeDisabled()
  expect(screen.getAllByText('Coming soon').length).toBeGreaterThan(0)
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


test('a link from search opens the tab and points a Spotlight at the named row', async () => {
  Element.prototype.scrollIntoView = vi.fn()
  renderAt('/preferences/player?tab=audio&setting=audio-lang')
  const spot = await screen.findByRole('dialog', { name: 'Setting: Preferred language' })
  expect(spot.textContent).toContain('audio language to prefer')
  expect(document.querySelector('[data-setting="audio-lang"][data-spot-target]')).toBeTruthy()
  expect(spot.querySelector('.spot-ring')).toBeNull()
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

test('Player Video shows Controls as a section of its own', () => {
  renderAt('/preferences/player')
  const controls = screen.getByRole('heading', { level: 2, name: 'Controls' }).closest('section')!
  expect(within(controls).getByText('Button style')).toBeInTheDocument()
  expect(within(controls).queryByText('Picture fit')).not.toBeInTheDocument()
})
