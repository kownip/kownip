import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { AuthProvider, ToastProvider } from '@kow/shared'
import { LoungePage } from './LoungePage'
import { LoungeWidget } from './LoungeWidget'
import { LoungeContext, type Lounge } from './useLounge'
import { SessionContext, type LoungeSession } from './session'
import { expectWire, makeLounge, makeMember, makeRoom } from './testing'

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status })
let current: unknown = null

beforeEach(() => {
  current = null
  vi.stubGlobal('scrollTo', vi.fn())
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const path = String(input).replace(/^.*\/api\/v1/, '')
    if (path === '/lounges/current') return current ? json(current) : json({ error: { code: 'not_found', message: 'no' } }, 404)
    if (path === '/lounges') return json({ items: [{ id: 'r2', name: 'Open house', host: { id: 'u3', name: 'Kim' }, member_count: 1, members: [], join: 'open', full: false }] })
    if (path.startsWith('/lounges/')) return json({ items: [] })
    return json({ id: 'u1', username: 'alex', display_name: 'Alex', is_admin: false })
  }))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals() })

function mount(ui: React.ReactNode, lounge: Lounge | null, session: Partial<LoungeSession> = {}) {
  const s: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn(), ...session }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AuthProvider>
        <MemoryRouter initialEntries={['/lounge']}>
          <ToastProvider><SessionContext.Provider value={s}><LoungeContext.Provider value={lounge}>{ui}</LoungeContext.Provider></SessionContext.Provider></ToastProvider>
        </MemoryRouter>
      </AuthProvider>
    </QueryClientProvider>,
  )
  return s
}

const host = makeMember()
const sam = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
const room = (o = {}, me = host) => makeLounge({ room: makeRoom(o), memberId: me.id, members: [host, sam], send: vi.fn(expectWire) })

test('no dot on the Lounge button, also for a member of a room (the page enters it by itself)', async () => {
  current = { id: 'r1', code: 'C', name: 'weebers', item: null }
  mount(<LoungeWidget />, null)
  const button = await screen.findByRole('button', { name: 'Lounge Rooms' })
  await new Promise((r) => setTimeout(r, 20))
  expect(button.querySelector('.lg-away')).toBeNull()
})

test('the page, not in a room: a code, Start, and the rooms to join; no Resume', async () => {
  current = { id: 'r1', code: 'C', name: 'weebers', item: null }
  mount(<LoungePage />, null)
  expect(screen.getByRole('heading', { name: 'Lounge Rooms', level: 1 })).toBeInTheDocument()
  expect(screen.getByRole('textbox', { name: 'Join with a code' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Start a Lounge Room' })).toBeInTheDocument()
  expect(await screen.findByRole('button', { name: /^Join Open house/ })).toBeInTheDocument()
  expect(screen.queryByRole('region', { name: 'Your room' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Resume' })).toBeNull()
})

test('the page, in a room as host: Now playing, members with actions, invite, settings, Leave and End', async () => {
  mount(<LoungePage />, room({ item_id: null, file_id: null, phase: 'idle' }))
  expect(screen.getByRole('heading', { name: 'Movie night', level: 1 })).toBeInTheDocument()
  expect(screen.getByRole('region', { name: 'Now playing' })).toHaveTextContent('No title yet')
  const members = within(screen.getByRole('list', { name: 'Members' }))
  expect(members.getByText('Sam')).toBeInTheDocument()
  fireEvent.click(members.getByRole('button', { name: /^Sam, .*Actions$/ }))
  expect(screen.getByRole('menuitem', { name: 'Make host' })).toBeInTheDocument()
  expect(screen.getByRole('menuitem', { name: 'Remove from room' })).toBeInTheDocument()
  fireEvent.click(members.getByRole('button', { name: /^Sam, .*Actions$/ })) // closes the menu
  expect(members.queryByRole('button', { name: /^Alex, .*Actions$/ })).toBeNull()
  expect(screen.getByRole('button', { name: /Copy invite link/ })).toBeInTheDocument()
  expect(screen.getByRole('region', { name: 'Settings' })).toBeInTheDocument()
  expect(screen.getByRole('button', { name: 'Leave room' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'End room' }))
  expect(await screen.findByRole('alertdialog', { name: 'End the room?' })).toBeInTheDocument()
})

test('the page, in a room as a member: Settings (own device settings), no member actions, no End', () => {
  mount(<LoungePage />, room({ host: 'u2' }, host))
  expect(screen.getByRole('region', { name: 'Settings' })).toBeInTheDocument()
  expect(screen.queryByRole('button', { name: /Actions$/ })).toBeNull()
  expect(screen.queryByRole('button', { name: 'End room' })).toBeNull()
  expect(screen.getByRole('button', { name: 'Leave room' })).toBeInTheDocument()
})
