import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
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

test('Lounge Rooms is its own page: General has no switch for it, /preferences/lounge does', async () => {
  const { unmount } = renderAt('/preferences/general')
  expect(await screen.findByRole('heading', { name: 'Swipe actions' })).toBeInTheDocument()
  expect(screen.queryByRole('switch', { name: 'Lounge Rooms' })).toBeNull()
  unmount()
  renderAt('/preferences/lounge')
  expect(await screen.findByRole('switch', { name: 'Lounge Rooms' })).toBeInTheDocument()
})
