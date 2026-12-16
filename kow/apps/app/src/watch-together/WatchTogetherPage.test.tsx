import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, Route, Routes } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { WatchTogetherInvitePage, WatchTogetherPage, WatchTogetherSettingsPage, WatchTogetherSettingsSectionPage } from './WatchTogetherPage'
import { WatchTogetherContext, type WatchTogether } from './useWatchTogether'
import { SessionContext, type WatchTogetherSession } from './session'
import { makeWatchTogether, makeMember, makeRoom } from './testing'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })

function mountPage(initial: string, watchTogether: WatchTogether | null, phone = true) {
  // The phone keeps the page of sections; a wide window has the desk (desk/WatchTogetherDesk.test.tsx).
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: phone && query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const path = String(input).replace(/^.*\/api\/v1/, '')
    if (path === '/watch-together/rooms/current') return json({ id: 'r1', code: 'CODE99', name: 'Treble', item: null })
    if (path === '/watch-together/rooms/r1/invitable') return json({ items: [] })
    if (path === '/auth/me') return json({ id: 'u1', username: 'admin', display_name: 'Admin', is_admin: true })
    return json({ items: [] })
  }))
  const session: WatchTogetherSession = { entered: watchTogether?.room ? { id: 'r1' } : null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
<ToastProvider>
      <AuthProvider>
        <MemoryRouter initialEntries={[initial]}>
          <SessionContext.Provider value={session}>
            <WatchTogetherContext.Provider value={watchTogether}>
              <Routes>
                <Route path="/watch-together" element={<WatchTogetherPage />} />
                <Route path="/watch-together/invite" element={<WatchTogetherInvitePage />} />
                <Route path="/watch-together/settings" element={<WatchTogetherSettingsPage />} />
                <Route path="/watch-together/settings/:section" element={<WatchTogetherSettingsSectionPage />} />
              </Routes>
            </WatchTogetherContext.Provider>
          </SessionContext.Provider>
        </MemoryRouter>
      </AuthProvider>
    </ToastProvider>
</QueryClientProvider>,
  )
}

test('in-room WatchTogetherPage keeps Invite and Settings on separate pages rather than inline', async () => {
  const watchTogether = makeWatchTogether({
    room: makeRoom({ name: 'Treble', item_id: null, file_id: null, phase: 'idle', settings: { name: 'Treble', access: 'open', max_members: 8, control: 'everyone', stall_policy: 'pause_once', gate_timeout_ms: 10_000, auto_next: true, queue_adds: 'ask' } }),
    memberId: 'u1:d1',
    members: [makeMember()],
  })
  mountPage('/watch-together', watchTogether)

  expect(screen.getByRole('heading', { level: 1, name: 'Treble' })).toBeTruthy()
  // Main room page does not inline the Invite search field or Room settings controls.
  expect(screen.queryByRole('textbox', { name: 'Find people to invite' })).toBeNull()
  expect(screen.queryByRole('switch', { name: 'Smooth Catch-Up' })).toBeNull()

  // Navigate to Invite page and back.
  fireEvent.click(screen.getByRole('button', { name: 'Invite' }))
  expect(await screen.findByRole('heading', { level: 1, name: 'Invite' })).toBeTruthy()
  expect(screen.getByRole('textbox', { name: 'Find people to invite' })).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Back' }))
  expect(await screen.findByRole('heading', { level: 1, name: 'Treble' })).toBeTruthy()

  // Navigate to Settings list, drill into Playback, and return.
  fireEvent.click(screen.getByRole('button', { name: 'Settings' }))
  expect(await screen.findByRole('heading', { level: 1, name: 'Room Settings' })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Room' })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Device' })).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Playback' }))
  expect(await screen.findByRole('heading', { level: 1, name: 'Playback' })).toBeTruthy()
  expect(screen.getByRole('button', { name: /^Wait for Slow Members:/ })).toBeTruthy()
  expect(screen.queryByRole('switch', { name: 'Smooth Catch-Up' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Back' }))
  expect(await screen.findByRole('heading', { level: 1, name: 'Room Settings' })).toBeTruthy()
})

test('non-host mobile settings pages hide host-only sections and fields', async () => {
  const watchTogether = makeWatchTogether({
    room: makeRoom({ name: 'Treble', host: 'u2', item_id: null, file_id: null, phase: 'idle' }),
    memberId: 'u1:d1',
    members: [makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' }), makeMember()],
  })
  mountPage('/watch-together/settings/room', watchTogether)

  // A direct visit to the host's Room section goes to Room settings. It holds only Device, so it shows its settings in
  // place of a list: no host setting, read-only or not.
  expect(await screen.findByRole('heading', { level: 1, name: 'Room Settings' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Room' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Playback' })).toBeNull()
  expect(screen.getByRole('switch', { name: 'Smooth Catch-Up' })).toBeTruthy()
  expect(screen.getByRole('switch', { name: 'Show Sync Meter' })).toBeTruthy()
  expect(screen.queryByRole('button', { name: /^Wait for Slow Members:/ })).toBeNull()
  expect(screen.queryByRole('button', { name: /^Who Can Join:/ })).toBeNull()
})
