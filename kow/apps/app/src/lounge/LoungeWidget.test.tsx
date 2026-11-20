import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { LoungeWidget } from './LoungeWidget'
import { LoungeContext, type Lounge } from './useLounge'
import { SessionContext, type LoungeSession } from './session'
import { makeLounge, makeMember, makeRoom } from './testing'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const ref = { id: 'm1', title: 'Dune', kind: 'movie' }
const entry = (o: object = {}) => ({ id: 'r1', name: 'Movie night', host: { id: 'u1', name: 'Alex' }, member_count: 2, join: 'open', full: false, item: ref, ...o })

function api(routes: Record<string, unknown>) {
  const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
    const path = String(input).replace(/^.*\/api\/v1/, '')
    if (path in routes) return json(routes[path])
    return json({ error: { code: 'not_found', message: 'no' } }, 404)
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

function mount(ui: ReactNode, o: { lounge?: Lounge | null; session?: Partial<LoungeSession> } = {}) {
  const session: LoungeSession = { entered: null, enter: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn(), ...o.session }
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <SessionContext.Provider value={session}>
        <LoungeContext.Provider value={o.lounge ?? null}>{ui}</LoungeContext.Provider>
      </SessionContext.Provider>
    </QueryClientProvider>,
  )
  return session
}

const open = () => fireEvent.click(screen.getByRole('button', { name: /^Lounge Room/ }))

const inRoom = (room = {}, me = {}, extra: Partial<Lounge> = {}) => makeLounge({
  room: makeRoom(room), memberId: 'u1:d1', members: [makeMember(me), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })], ...extra,
})

test('not in a room: lists rooms with marks and the hint to start one', async () => {
  api({ '/lounges': { items: [entry(), entry({ id: 'r2', name: 'Locked', join: 'locked', item: undefined }), entry({ id: 'r3', name: 'Packed', full: true })] }, '/lounges/current': null })
  mount(<LoungeWidget />)
  open()
  expect(await screen.findByRole('button', { name: /^Movie night/ })).toBeTruthy()
  expect(screen.getByRole('button', { name: /^Locked/ })).toBeTruthy()
  expect((screen.getByRole('button', { name: /^Packed/ }) as HTMLButtonElement).disabled).toBe(true)
  expect(screen.getByText("Start a room from a title's page.")).toBeTruthy()
})

test('an open room joins at once', async () => {
  api({ '/lounges': { items: [entry()] } })
  const session = mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: /^Movie night/ }))
  expect(session.enter).toHaveBeenCalledWith({ id: 'r1' })
})

test('a locked room asks for the code before it joins', async () => {
  api({ '/lounges': { items: [entry({ id: 'r2', name: 'Locked', join: 'locked', item: undefined })] } })
  const session = mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: /^Locked/ }))
  expect(session.enter).not.toHaveBeenCalled()
  fireEvent.change(screen.getByLabelText('Code for Locked'), { target: { value: 'ABCD-1234' } })
  fireEvent.submit(screen.getByLabelText('Code for Locked').closest('form')!)
  expect(session.enter).toHaveBeenCalledWith({ id: 'r2', code: 'ABCD-1234' })
})

test('in a room: name, title, members, code, and the badge counts people', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'ABCD-1234', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom(), session: { entered: { id: 'r1' } } })
  expect(screen.getByRole('button', { name: /2 members/ })).toBeTruthy()
  open()
  expect(await screen.findByText('ABCD-1234')).toBeTruthy()
  expect(screen.getByText('Dune')).toBeTruthy()
  expect(screen.getByRole('list', { name: 'Members' }).querySelectorAll('li').length).toBe(2)
  expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy()
  expect(screen.getByRole('button', { name: 'Open player' })).toBeTruthy()
})

test('leave sends leave and exits; the host is told who takes over', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom()
  const send = vi.fn()
  lounge.send = send
  const session = mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Leave room' }))
  expect(screen.getByText(/Sam becomes the host/)).toBeTruthy()
  expect(send).not.toHaveBeenCalled()
  fireEvent.click(screen.getAllByRole('button', { name: 'Leave room' }).at(-1)!)
  expect(send).toHaveBeenCalledWith({ t: 'leave' })
  expect(session.exit).toHaveBeenCalled()
})

test('a guest leaves without a question', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom({ host: 'u2' })
  const send = vi.fn()
  lounge.send = send
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Leave room' }))
  expect(send).toHaveBeenCalledWith({ t: 'leave' })
})

test('settings are read-only for a guest and editable for the host', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom({ host: 'u2' }) })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Settings' }))
  expect(screen.getByText('Only the host can change these.')).toBeTruthy()
  expect((screen.getByRole('switch', { name: 'Play the next episode' }) as HTMLButtonElement).disabled ?? true).toBe(true)
  cleanup()

  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom()
  const send = vi.fn()
  lounge.send = send
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Settings' }))
  expect(screen.queryByText('Only the host can change these.')).toBeNull()
  fireEvent.click(screen.getByRole('switch', { name: 'Play the next episode' }))
  expect(send).toHaveBeenCalledWith({ t: 'set_settings', settings: { auto_next: true } })
  fireEvent.click(screen.getByRole('button', { name: 'Remove Sam' }))
  expect(send).toHaveBeenCalledWith({ t: 'kick', member: 'u2:d2' })
  fireEvent.click(screen.getByRole('button', { name: 'Make Sam the host' }))
  expect(send).toHaveBeenCalledWith({ t: 'transfer', member: 'u2:d2' })
})

test('the acting host can change settings but not remove the host', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom({ host: 'u2', acting_host: 'u1:d1' })
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Settings' }))
  expect(screen.queryByText('Only the host can change these.')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Remove Sam' })).toBeNull()
})

test('a prompt makes the button pulse', () => {
  api({})
  mount(<LoungeWidget />, { lounge: inRoom({}, {}, { joinPrompt: [makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' })] }) })
  expect(screen.getByRole('button', { name: /needs you/ }).getAttribute('data-pulse')).toBe('true')
})
