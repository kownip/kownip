import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { LoungeWidget } from './LoungeWidget'
import { LoungeContext, type Lounge } from './useLounge'
import { SessionContext, type LoungeSession } from './session'
import { expectWire, makeLounge, makeMember, makeRoom } from './testing'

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

test('not in a room: lists rooms with marks, and a room with no title says so', async () => {
  api({ '/lounges': { items: [entry(), entry({ id: 'r2', name: 'Locked', join: 'locked', item: undefined }), entry({ id: 'r3', name: 'Packed', full: true })] }, '/lounges/current': null })
  mount(<LoungeWidget />)
  open()
  expect(await screen.findByRole('button', { name: /^Movie night/ })).toBeTruthy()
  expect(screen.getByRole('button', { name: /^Locked/ })).toBeTruthy()
  expect((screen.getByRole('button', { name: /^Packed/ }) as HTMLButtonElement).disabled).toBe(true)
  expect(screen.getByRole('button', { name: /^Locked/ }).textContent).toContain('No title yet')
  expect(screen.queryByText("Start a room from a title's page.")).toBeNull()
})

test('not in a room: Start a Lounge Room creates a room with no title and enters it', async () => {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input).replace(/^.*\/api\/v1/, '')
    if (path === '/lounges' && init?.method === 'POST') return json({ id: 'r9', code: 'C', name: 'Velvet Otter' }, 201)
    if (path === '/lounges') return json({ items: [] })
    return json({ error: { code: 'not_found', message: 'no' } }, 404)
  })
  vi.stubGlobal('fetch', fetchMock)
  const session = mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Start a Lounge Room' }))
  fireEvent.click(screen.getByRole('button', { name: 'Start room' }))
  await waitFor(() => expect(session.enter).toHaveBeenCalledWith({ id: 'r9' }))
  const post = fetchMock.mock.calls.find(([, init]) => init?.method === 'POST')!
  expect(JSON.parse(String(post[1]!.body))).toEqual({})
})

test('not in a room: the name is sent when typed, and still no title', async () => {
  const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => init?.method === 'POST' ? json({ id: 'r9', code: 'C', name: 'Fun' }, 201) : json({ items: [] }))
  vi.stubGlobal('fetch', fetchMock)
  mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Start a Lounge Room' }))
  fireEvent.change(screen.getByRole('textbox', { name: 'Name (optional)' }), { target: { value: ' Fun ' } })
  fireEvent.click(screen.getByRole('button', { name: 'Start room' }))
  await waitFor(() => expect(fetchMock.mock.calls.some(([, init]) => init?.method === 'POST')).toBe(true))
  const post = fetchMock.mock.calls.find(([, init]) => init?.method === 'POST')!
  expect(JSON.parse(String(post[1]!.body))).toEqual({ name: 'Fun' })
})

const idle = { item_id: null, file_id: null, phase: 'idle' } as const

test('a room with no title: the host is told how to choose one, and there is no Open player', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'ABCD-1234', name: 'Movie night' } })
  mount(<LoungeWidget />, { lounge: inRoom(idle), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('ABCD-1234')).toBeTruthy()
  expect(screen.getByText('No title yet')).toBeTruthy()
  expect(screen.getByRole('status').textContent).toBe('Waiting for a title')
  expect(screen.getByText('Open a title and choose Play in Lounge Room.')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Open player' })).toBeNull()
})

test('a room with no title: the acting host is told too, a member is not', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night' } })
  mount(<LoungeWidget />, { lounge: inRoom({ ...idle, host: 'u9', acting_host: 'u1:d1' }), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('Open a title and choose Play in Lounge Room.')).toBeTruthy()
  cleanup()
  mount(<LoungeWidget />, { lounge: inRoom({ ...idle, host: 'u9' }), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('No title yet')).toBeTruthy()
  expect(screen.queryByText('Open a title and choose Play in Lounge Room.')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Open player' })).toBeNull()
  expect(screen.getByRole('status').textContent).toBe('Waiting for a title')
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
  const send = vi.fn(expectWire)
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
  const send = vi.fn(expectWire)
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
  const send = vi.fn(expectWire)
  lounge.send = send
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Settings' }))
  expect(screen.queryByText('Only the host can change these.')).toBeNull()
  fireEvent.click(screen.getByRole('switch', { name: 'Play the next episode' }))
  expect(send).toHaveBeenCalledWith({ t: 'set_settings', auto_next: true })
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

const people = { items: [{ id: 'u5', name: 'Kim', own_access: true }, { id: 'u6', name: 'Sam Lee', own_access: false }] }
async function openInvite(lounge: Lounge) {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref }, '/lounges/r1/invitable': people })
  mount(<LoungeWidget />, { lounge, session: { entered: { id: 'r1' } } })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Invite' }))
  await screen.findByText('Kim')
}

test('invite lists people from the room and marks those without access', async () => {
  await openInvite(inRoom())
  expect(screen.getByText('No access')).toBeTruthy()
  expect(screen.queryByText('Invites need the users list.')).toBeNull()
})

test('inviting someone with access sends invite only', async () => {
  const lounge = inRoom()
  lounge.send = vi.fn(expectWire)
  await openInvite(lounge)
  fireEvent.click(screen.getByRole('button', { name: 'Invite Kim' }))
  expect(lounge.send).toHaveBeenCalledTimes(1)
  expect(lounge.send).toHaveBeenCalledWith({ t: 'invite', user_ids: ['u5'] })
})

test('inviting someone without access asks, then sends invite and share', async () => {
  const lounge = inRoom()
  lounge.send = vi.fn(expectWire)
  await openInvite(lounge)
  fireEvent.click(screen.getByRole('button', { name: 'Invite Sam Lee' }))
  expect(screen.getByText("Sam Lee can't access this title. Share it for this room?")).toBeTruthy()
  expect(lounge.send).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'Share' }))
  expect(lounge.send).toHaveBeenNthCalledWith(1, { t: 'invite', user_ids: ['u6'] })
  expect(lounge.send).toHaveBeenNthCalledWith(2, { t: 'share', user_ids: ['u6'] })
})

test('declining the share sends nothing', async () => {
  const lounge = inRoom()
  lounge.send = vi.fn(expectWire)
  await openInvite(lounge)
  fireEvent.click(screen.getByRole('button', { name: 'Invite Sam Lee' }))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(lounge.send).not.toHaveBeenCalled()
})

test('an empty list says no one is left to invite', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref }, '/lounges/r1/invitable': { items: [] } })
  mount(<LoungeWidget />, { lounge: inRoom(), session: { entered: { id: 'r1' } } })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Invite' }))
  expect(await screen.findByText('No one to invite.')).toBeTruthy()
})

async function openSettings(lounge: Lounge) {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Settings' }))
}

test('every setting sends a flat set_settings with only its own field', async () => {
  const lounge = inRoom()
  const send = vi.fn(expectWire)
  lounge.send = send
  await openSettings(lounge)
  fireEvent.click(screen.getByRole('radio', { name: 'Host only' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', control: 'host' })
  fireEvent.click(screen.getByRole('radio', { name: 'Never' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', stall_policy: 'never' })
  fireEvent.click(screen.getByRole('radio', { name: 'Hidden' }))
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', access: 'hidden' })
  const name = screen.getByRole('textbox', { name: 'Name' })
  fireEvent.change(name, { target: { value: '  Night in  ' } })
  fireEvent.keyDown(name, { key: 'Enter' })
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', name: 'Night in' })
  fireEvent.change(screen.getByRole('slider', { name: /Member limit/ }), { target: { value: '5' } })
  await waitFor(() => expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', max_members: 5 }))
  fireEvent.change(screen.getByRole('slider', { name: /Wait time/ }), { target: { value: '12' } })
  await waitFor(() => expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', gate_timeout_ms: 12_000 }))
  for (const [frame] of send.mock.calls) expect(frame).not.toHaveProperty('settings')
})

test('the acting host hands the acting role on with transfer_acting', async () => {
  const lounge = makeLounge({
    room: makeRoom({ host: 'u2', acting_host: 'u1:d1' }),
    memberId: 'u1:d1',
    members: [
      makeMember(),
      makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam', connected: false }),
      makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' }),
    ],
  })
  const send = vi.fn(expectWire)
  lounge.send = send
  await openSettings(lounge)
  fireEvent.click(screen.getByRole('button', { name: 'Give Kim the acting role' }))
  expect(send).toHaveBeenCalledWith({ t: 'transfer_acting', member: 'u3:d3' })
  expect(screen.queryByRole('button', { name: 'Make Kim the host' })).toBeNull()
})

test('an invited person can be uninvited, and invited again', async () => {
  const lounge = inRoom()
  lounge.send = vi.fn(expectWire)
  await openInvite(lounge)
  fireEvent.click(screen.getByRole('button', { name: 'Invite Kim' }))
  expect(screen.queryByRole('button', { name: 'Invite Kim' })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: 'Uninvite Kim' }))
  expect(lounge.send).toHaveBeenLastCalledWith({ t: 'uninvite', user_id: 'u5' })
  expect(screen.getByRole('button', { name: 'Invite Kim' })).toBeTruthy()
})

test('the host ends the room after a question; the acting host and a guest have no such button', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom()
  lounge.send = vi.fn(expectWire)
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'End room' }))
  expect(screen.getByText('The room ends for everyone.')).toBeTruthy()
  expect(lounge.send).not.toHaveBeenCalled()
  fireEvent.click(screen.getAllByRole('button', { name: 'End room' }).at(-1)!)
  expect(lounge.send).toHaveBeenCalledWith({ t: 'end' })
  cleanup()

  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom({ host: 'u2', acting_host: 'u1:d1' }) })
  open()
  await screen.findByRole('button', { name: 'Leave room' })
  expect(screen.queryByRole('button', { name: 'End room' })).toBeNull()
})

test('cancelling the End room question sends nothing', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom()
  lounge.send = vi.fn(expectWire)
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'End room' }))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(lounge.send).not.toHaveBeenCalled()
})
