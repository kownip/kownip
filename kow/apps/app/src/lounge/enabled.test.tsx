import { useEffect, type ReactNode } from 'react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { loungeEnabled, loungePlace, setLoungeEnabled, setLoungePlace, useLoungePlace } from './enabled'
import { LoungeWidget } from './LoungeWidget'
import { LoungeContext, type Lounge } from './useLounge'
import { LoungeRoot, SessionContext, useLoungeSession, type LoungeSession } from './session'
import { makeLounge, makeMember, makeRoom } from './testing'
import { LoungeRoomsSwitch } from '../preferences/LoungeRooms'

const auth = vi.hoisted(() => ({ state: { status: 'signedIn', user: { id: 7 } } as unknown }))
const provider = vi.hoisted(() => ({ url: null as string | null }))
vi.mock('@kow/shared', async (orig) => ({ ...(await orig<object>()), useAuth: () => ({ state: auth.state }) }))
vi.mock('./LoungeProvider', () => ({
  LoungeProvider: (p: { url: string | null; children: ReactNode }) => { provider.url = p.url; return <>{p.children}</> },
}))

beforeEach(() => {
  localStorage.clear()
  vi.stubGlobal('fetch', vi.fn(async () => new Response('null', { status: 200 })))
})
afterEach(() => { cleanup(); vi.unstubAllGlobals(); auth.state = { status: 'signedIn', user: { id: 7 } }; provider.url = null })

/* ---- the store ---- */

test('Lounge Rooms is on by default, for a user and without one', () => {
  expect(loungeEnabled('7')).toBe(true)
  expect(loungeEnabled(null)).toBe(true)
})

test('the value is saved, and each user on the device has their own', () => {
  setLoungeEnabled('7', false)
  expect(loungeEnabled('7')).toBe(false)
  expect(loungeEnabled('8')).toBe(true)
  setLoungeEnabled('7', true)
  expect(loungeEnabled('7')).toBe(true)
})

test('a value that is not true or false counts as on', () => {
  localStorage.setItem('kownip.lounge.enabled.7', 'nope')
  expect(loungeEnabled('7')).toBe(true)
})

test('the place is the bottom bar by default, each user has their own, and only top is read as top', () => {
  expect(loungePlace('7')).toBe('bottom')
  expect(loungePlace(null)).toBe('bottom')
  setLoungePlace('7', 'top')
  expect(loungePlace('7')).toBe('top')
  expect(loungePlace('8')).toBe('bottom')
  setLoungePlace('7', 'bottom')
  expect(loungePlace('7')).toBe('bottom')
  localStorage.setItem('kownip.lounge.place.7', 'nope')
  expect(loungePlace('7')).toBe('bottom')
})

test('a component that reads the place updates when it changes', () => {
  const Place = () => <output>{useLoungePlace()}</output>
  render(<Place />)
  expect(screen.getByRole('status').textContent).toBe('bottom')
  act(() => setLoungePlace('7', 'top'))
  expect(screen.getByRole('status').textContent).toBe('top')
})

/* ---- the buttons ---- */

const session = (o: Partial<LoungeSession> = {}): LoungeSession => ({ entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn(), ...o })

function mount(ui: ReactNode, lounge: Lounge | null = null, s: LoungeSession = session()) {
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SessionContext.Provider value={s}><LoungeContext.Provider value={lounge}>{ui}</LoungeContext.Provider></SessionContext.Provider>
    </QueryClientProvider>,
  )
  return s
}

const host = (send = vi.fn()) => makeLounge({ room: makeRoom(), memberId: 'u7:d1', send,
  members: [makeMember({ id: 'u7:d1', user_id: '7', name: 'Me' }), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })], })
const hostRoom = (lounge: Lounge) => ({ ...lounge, room: makeRoom({ host: '7' }) })

test('while it is off there is no header button and no player button, and turning it on brings them back', () => {
  setLoungeEnabled('7', false)
  mount(<><LoungeWidget /><LoungeWidget variant="player" /></>, host(), session({ entered: { id: 'r1' } }))
  expect(screen.queryByRole('button', { name: /^Lounge Room/ })).toBeNull()
  act(() => setLoungeEnabled('7', true))
  expect(screen.getAllByRole('button', { name: /^Lounge Room/ })).toHaveLength(2)
})

/* ---- the Preferences switch ---- */

test('out of a room the switch turns Lounge Rooms off at once', () => {
  mount(<LoungeRoomsSwitch />)
  const sw = screen.getByRole('switch', { name: 'Lounge Rooms' })
  expect(sw).toHaveAttribute('aria-checked', 'true')
  fireEvent.click(sw)
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(loungeEnabled('7')).toBe(false)
  expect(sw).toHaveAttribute('aria-checked', 'false')
  fireEvent.click(sw)
  expect(loungeEnabled('7')).toBe(true)
})

test('in a room it asks first: the host is told who takes over, and confirming leaves the room and turns it off', () => {
  const send = vi.fn()
  const s = mount(<LoungeRoomsSwitch />, hostRoom(host(send)), session({ entered: { id: 'r1' } }))
  fireEvent.click(screen.getByRole('switch', { name: 'Lounge Rooms' }))
  const dialog = screen.getByRole('alertdialog')
  expect(dialog.textContent).toContain('You leave the room Movie night.')
  expect(dialog.textContent).toContain('Sam becomes the host when you leave.')
  expect(loungeEnabled('7')).toBe(true)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Leave and turn off' }))
  expect(send).toHaveBeenCalledWith({ t: 'leave' })
  expect(s.exit).toHaveBeenCalled()
  expect(loungeEnabled('7')).toBe(false)
})

test('in a room, Cancel changes nothing', () => {
  const send = vi.fn()
  const s = mount(<LoungeRoomsSwitch />, host(send), session({ entered: { id: 'r1' } }))
  fireEvent.click(screen.getByRole('switch', { name: 'Lounge Rooms' }))
  expect(screen.getByRole('alertdialog').textContent).not.toContain('becomes the host')
  fireEvent.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: 'Cancel' }))
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(send).not.toHaveBeenCalled()
  expect(s.exit).not.toHaveBeenCalled()
  expect(loungeEnabled('7')).toBe(true)
  expect(screen.getByRole('switch', { name: 'Lounge Rooms' })).toHaveAttribute('aria-checked', 'true')
})

/* ---- LoungeRoot ---- */

const seen = { session: null as LoungeSession | null }
const Probe = () => { const s = useLoungeSession(); useEffect(() => { seen.session = s }); return null }

test('while it is off LoungeRoot opens no socket and asks moss for no room; on again, it works without a reload', () => {
  setLoungeEnabled('7', false)
  const client = new QueryClient()
  render(<QueryClientProvider client={client}><LoungeRoot><Probe /></LoungeRoot></QueryClientProvider>)
  act(() => seen.session!.enter({ id: 'r1' }))
  expect(seen.session!.entered).toBeNull()
  expect(provider.url).toBeNull()
  expect(vi.mocked(fetch)).not.toHaveBeenCalled()
  act(() => setLoungeEnabled('7', true))
  act(() => seen.session!.enter({ id: 'r1' }))
  expect(provider.url).toContain('/lounges/r1/ws')
})
