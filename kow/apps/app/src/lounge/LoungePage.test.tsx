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

test('the page, not in a room: the rooms to join, then Join with code and Create room; no Resume', async () => {
  current = { id: 'r1', code: 'C', name: 'weebers', item: null }
  mount(<LoungePage />, null)
  expect(screen.getByRole('heading', { name: 'Lounge Rooms', level: 1 })).toBeInTheDocument()
  expect(await screen.findByRole('button', { name: /^Join Open house/ })).toBeInTheDocument()
  expect(screen.queryByRole('textbox')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Join with code' }))
  expect(screen.getByRole('textbox', { name: 'Join with a code' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  fireEvent.click(screen.getByRole('button', { name: 'Create room' }))
  expect(screen.getByRole('textbox')).toBeInTheDocument()
  expect(screen.queryByRole('region', { name: 'Your room' })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Resume' })).toBeNull()
})

test('the page, not in a room: the rooms come before the actions', async () => {
  mount(<LoungePage />, null)
  const open = await screen.findByRole('button', { name: /^Join Open house/ })
  const code = screen.getByRole('button', { name: 'Join with code' })
  const create = screen.getByRole('button', { name: 'Create room' })
  expect(open.compareDocumentPosition(code) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  expect(open.compareDocumentPosition(create) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
})

test('the page, not in a room: the actions are the last part of the page, in the foot', async () => {
  mount(<LoungePage />, null)
  await screen.findByRole('button', { name: /^Join Open house/ })
  const main = screen.getByRole('main')
  const foot = main.lastElementChild as HTMLElement
  expect(foot).toHaveClass('lgp-foot')
  expect(within(foot).getByRole('button', { name: 'Join with code' })).toBeInTheDocument()
  expect(within(foot).getByRole('button', { name: 'Create room' })).toBeInTheDocument()
  fireEvent.click(within(foot).getByRole('button', { name: 'Join with code' }))
  expect(within(foot).getByRole('textbox', { name: 'Join with a code' })).toBeInTheDocument()
})

test('the page, in a room: Leave and End are the last part of the page, in the foot', () => {
  mount(<LoungePage />, room())
  const foot = screen.getByRole('main').lastElementChild as HTMLElement
  expect(foot).toHaveClass('lgp-foot')
  expect(within(foot).getByRole('button', { name: 'Leave room' })).toBeInTheDocument()
  expect(within(foot).getByRole('button', { name: 'End room' })).toBeInTheDocument()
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
