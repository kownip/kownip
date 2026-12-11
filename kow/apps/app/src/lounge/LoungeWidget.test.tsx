import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { SlidersIcon } from '@kow/shared'
import { LoungeWidget } from './LoungeWidget'
import { LoungeContext, type Lounge } from './useLounge'
import { SessionContext, type LoungeSession } from './session'
import { expectWire, makeLounge, makeMember, makeRoom } from './testing'
import { PlayContext } from '../player/context'
import { NoticeContext } from './LoungeBridge'
import { inviteLink } from './views/Invite'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const ref = { id: 'm1', title: 'Dune', kind: 'movie' }
const entry = (o: object = {}) => ({ id: 'r1', name: 'Movie night', host: { id: 'u1', name: 'Alex' }, member_count: 2, members: [], join: 'open', full: false, item: ref, ...o })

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
  const session: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn(), ...o.session }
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

test('a room card shows the host in front with a crown, then at most 3 other members', async () => {
  const members = ['Bo', 'Cy', 'Di', 'Ed'].map((name, i) => ({ id: `m${i}`, name }))
  api({ '/lounges': { items: [entry({ member_count: 5, members: [{ id: 'u1', name: 'Alex' }, ...members] })] }, '/lounges/current': null })
  mount(<LoungeWidget />)
  open()
  const card = (await screen.findByRole('button', { name: /^Join Movie night/ })).closest('li')!
  const faces = [...card.querySelectorAll('.lg-face')]
  expect(faces.map((f) => f.textContent)).toEqual(['A', 'B', 'C', 'D'])
  expect(faces[0]!.hasAttribute('data-host')).toBe(true)
  expect(faces[0]!.querySelector('.lg-face-crown')).not.toBeNull()
  expect(card.querySelectorAll('.lg-face-crown')).toHaveLength(1)
})

test('not in a room: lists rooms with marks, and a room with no title says so', async () => {
  api({ '/lounges': { items: [entry(), entry({ id: 'r2', name: 'Locked', join: 'locked', item: undefined }), entry({ id: 'r3', name: 'Packed', full: true })] }, '/lounges/current': null })
  mount(<LoungeWidget />)
  open()
  expect(await screen.findByRole('button', { name: /^Join Movie night/ })).toBeTruthy()
  expect(screen.getByRole('button', { name: /^Join Locked/ })).toBeTruthy()
  expect((screen.getByRole('button', { name: /^Join Packed/ }) as HTMLButtonElement).disabled).toBe(true)
  expect(screen.getByRole('button', { name: /^Join Locked/ }).closest('li')!.textContent).toContain('No title yet')
  expect(screen.queryByText("Start a room from a title's page.")).toBeNull()
})

test('a member of a listed room is never offered Resume: the page enters the room by itself', async () => {
  api({ '/lounges': { items: [entry({ id: 'rx', name: 'weebers' })] }, '/lounges/current': { id: 'rx', name: 'weebers', code: 'C', item: ref } })
  mount(<LoungeWidget />)
  open()
  expect(await screen.findByRole('button', { name: /^Join weebers/ })).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Resume' })).toBeNull()
  expect(screen.queryByText(/Your room/)).toBeNull()
})

test('a member of room X still sees the other rooms to join', async () => {
  api({ '/lounges': { items: [entry({ id: 'rx', name: 'weebers' }), entry()] }, '/lounges/current': { id: 'rx', name: 'weebers', code: 'C', item: ref } })
  mount(<LoungeWidget />)
  open()
  expect(await screen.findByRole('button', { name: /^Join Movie night/ })).toBeTruthy()
  expect(screen.getAllByText('weebers')).toHaveLength(1)
})

test('not in a room: Create room opens a name field in focus; Create room there makes a room with no title and enters it', async () => {
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input).replace(/^.*\/api\/v1/, '')
    if (path === '/lounges' && init?.method === 'POST') return json({ id: 'r9', code: 'C', name: 'Velvet Otter' }, 201)
    if (path === '/lounges') return json({ items: [] })
    return json({ error: { code: 'not_found', message: 'no' } }, 404)
  })
  vi.stubGlobal('fetch', fetchMock)
  const session = mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Create room' }))
  const field = screen.getByRole('textbox', { name: 'Room name (optional)' })
  expect(document.activeElement).toBe(field)
  fireEvent.click(screen.getByRole('button', { name: 'Create room' }))
  await waitFor(() => expect(session.enter).toHaveBeenCalledWith({ id: 'r9' }))
  const post = fetchMock.mock.calls.find(([, init]) => init?.method === 'POST')!
  expect(JSON.parse(String(post[1]!.body))).toEqual({})
})

test('not in a room: the name is sent when typed, and still no title', async () => {
  const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => init?.method === 'POST' ? json({ id: 'r9', code: 'C', name: 'Fun' }, 201) : json({ items: [] }))
  vi.stubGlobal('fetch', fetchMock)
  mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Create room' }))
  fireEvent.change(screen.getByRole('textbox', { name: 'Room name (optional)' }), { target: { value: ' Fun ' } })
  fireEvent.submit(screen.getByRole('textbox', { name: 'Room name (optional)' }).closest('form')!)
  await waitFor(() => expect(fetchMock.mock.calls.some(([, init]) => init?.method === 'POST')).toBe(true))
  const post = fetchMock.mock.calls.find(([, init]) => init?.method === 'POST')!
  expect(JSON.parse(String(post[1]!.body))).toEqual({ name: 'Fun' })
})

test('not in a room: Join with code opens the code field in focus; Esc or Cancel brings the two buttons back', async () => {
  vi.stubGlobal('fetch', vi.fn(async () => json({ items: [] })))
  mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Join with code' }))
  const field = screen.getByRole('textbox', { name: 'Join with a code' })
  expect(document.activeElement).toBe(field)
  expect(screen.queryByRole('button', { name: 'Create room' })).toBeNull()
  fireEvent.keyDown(field, { key: 'Escape' })
  expect(screen.queryByRole('textbox', { name: 'Join with a code' })).toBeNull()
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Join with code' }))
  expect(screen.getByRole('button', { name: 'Create room' })).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: 'Join with code' }))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(screen.getByRole('button', { name: 'Create room' })).toBeTruthy()
})

const idle = { item_id: null, file_id: null, phase: 'idle' } as const

test('a room with no title: the host is told how to choose one, and there is no Open player', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'ABCD-1234', name: 'Movie night' } })
  mount(<LoungeWidget />, { lounge: inRoom(idle), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('No title yet')).toBeTruthy()
  expect(screen.getByText('Play any title to watch it here.')).toBeTruthy()
  expect(screen.queryByRole('button', { name: 'Open player' })).toBeNull()
  expect(screen.queryByText('ABCD-1234')).toBeNull() // the code is in the Invite view now
})

test('a room with no title: the acting host is told too, a member is told who picks', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night' } })
  mount(<LoungeWidget />, { lounge: inRoom({ ...idle, host: 'u9', acting_host: 'u1:d1' }), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('Play any title to watch it here.')).toBeTruthy()
  cleanup()
  const lounge = inRoom({ ...idle, host: 'u2' })
  mount(<LoungeWidget />, { lounge, session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('No title yet')).toBeTruthy()
  expect(screen.getByText('Sam picks what to watch.')).toBeTruthy()
  expect(screen.queryByText('Play any title to watch it here.')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Open player' })).toBeNull()
})

test('after the host stopped the video, the panel says who did it', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night' } })
  mount(<LoungeWidget />, { lounge: inRoom({ ...idle, host: 'u2' }, {}, { stoppedBy: 'Sam' }), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('Sam stopped the video')).toBeTruthy()
})

test('an open room joins at once', async () => {
  api({ '/lounges': { items: [entry()] } })
  const session = mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: /^Join Movie night/ }))
  expect(session.enter).toHaveBeenCalledWith({ id: 'r1' })
})

test('a locked room asks for the code before it joins', async () => {
  api({ '/lounges': { items: [entry({ id: 'r2', name: 'Locked', join: 'locked', item: undefined })] } })
  const session = mount(<LoungeWidget />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: /^Join Locked/ }))
  expect(session.enter).not.toHaveBeenCalled()
  fireEvent.change(screen.getByLabelText('Code for Locked'), { target: { value: 'ABCD-1234' } })
  fireEvent.submit(screen.getByLabelText('Code for Locked').closest('form')!)
  expect(session.enter).toHaveBeenCalledWith({ id: 'r2', code: 'ABCD-1234' })
})

test('in a room: the Now Playing card, the members with marks, and the badge counts people', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'ABCD-1234', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom(), session: { entered: { id: 'r1' } } })
  expect(screen.getByRole('button', { name: /2 members/ })).toBeTruthy()
  open()
  expect(await screen.findByText('Dune', { selector: '.lg-now-show' })).toBeTruthy()
  expect(screen.getByRole('status').textContent).toBe('Now playing · Paused')
  const rows = screen.getByRole('list', { name: 'Members' }).querySelectorAll('li')
  expect(rows.length).toBe(2)
  expect(rows[0]!.textContent).toContain('In sync')
  expect(screen.getByRole('button', { name: 'Open player' }).getAttribute('title')).toBe('Open player')
  expect(screen.queryByText('ABCD-1234')).toBeNull()
  expect(screen.queryByRole('heading', { name: 'Movie night' })).toBeNull() // no header: the pill shows the room
})

test('an episode card shows the show, then the season, episode and title, and the time left', async () => {
  api({
    '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: { id: 'm1', title: 'SPY x FAMILY S01E04 - The School', kind: 'episode' } },
    '/episodes/m1': { id: 'm1', series_id: 's1', runtime_s: 1440, files: [{ id: 'f1', duration_ms: 1_400_000 }] },
  })
  mount(<LoungeWidget />, { lounge: inRoom({ position_ms: 60_000 }), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('SPY x FAMILY', { selector: '.lg-now-show' })).toBeTruthy()
  expect(screen.getByText('S1 · E4 · The School')).toBeTruthy()
  expect(await screen.findByText('22:20 left')).toBeTruthy()
  expect(screen.getByText('1:00')).toBeTruthy()
})

test('tapping the card opens the player', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const play = vi.fn()
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <PlayContext.Provider value={play}>
        <LoungeContext.Provider value={inRoom()}><LoungeWidget /></LoungeContext.Provider>
      </PlayContext.Provider>
    </QueryClientProvider>,
  )
  open()
  fireEvent.click(await screen.findByText('Dune', { selector: '.lg-now-show' }))
  expect(play).toHaveBeenCalledWith({ id: 'm1', title: 'Dune' })
})

test('the bottom row: the host has Invite, Settings, Leave and End; the acting host has no End; a member has Settings (its own device settings) but no End', async () => {
  const names = () => [...document.querySelectorAll('.lg-view .lg-act')].map((b) => b.getAttribute('aria-label'))
  const settings = () => document.querySelector('.lg-bar .lg-bar-settings')
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom() })
  open()
  await screen.findByText('Dune', { selector: '.lg-now-show' })
  expect(names()).toEqual(['Open player', 'Invite', 'Leave room', 'End room'])
  expect(settings()?.textContent).toBe('Settings')
  for (const b of document.querySelectorAll('.lg-view .lg-act')) expect(b.getAttribute('title')).toBe(b.getAttribute('aria-label'))
  expect(screen.getByRole('button', { name: 'End room' }).getAttribute('data-tone')).toBe('danger')
  cleanup()
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom({ host: 'u2', acting_host: 'u1:d1' }) })
  open()
  await screen.findByText('Dune', { selector: '.lg-now-show' })
  expect(names()).toEqual(['Open player', 'Invite', 'Leave room'])
  expect(settings()).not.toBeNull()
  cleanup()
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom({ host: 'u2' }) })
  open()
  await screen.findByText('Dune', { selector: '.lg-now-show' })
  expect(names()).toEqual(['Open player', 'Invite', 'Leave room'])
  expect(settings()).not.toBeNull()
})

test('a member row shows Idle with a grey dot, and a member being waited for has an amber dot', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = makeLounge({
    room: makeRoom({ phase: 'waiting', waiting_on: ['u3:d3'] }), memberId: 'u1:d1',
    members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam', watching: false }), makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' })],
  })
  mount(<LoungeWidget />, { lounge })
  open()
  await screen.findByText('Dune', { selector: '.lg-now-show' })
  const rows = [...screen.getByRole('list', { name: 'Members' }).querySelectorAll('li')]
  expect(rows[1]!.textContent).toContain('Idle')
  expect(rows[1]!.querySelector('.lg-dot')!.getAttribute('data-dot')).toBe('quiet')
  expect(rows[2]!.textContent).toContain('Being waited for')
  expect(rows[2]!.querySelector('.lg-dot')!.getAttribute('data-dot')).toBe('warn')
  expect(rows[0]!.querySelector('.lg-dot')!.getAttribute('data-dot')).toBe('sync')
})

test('leave sends leave and exits; the host is told who takes over', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom()
  const send = vi.fn(expectWire)
  lounge.send = send
  const session = mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Leave room' }))
  expect(within(screen.getByRole('group', { name: 'Leave the room' })).getByText("Leave? Sam becomes host.")).toBeTruthy()
  expect(send).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'Leave' }))
  expect(send).toHaveBeenCalledWith({ t: 'leave' })
  expect(session.exit).toHaveBeenCalled()
})

test('a guest is asked in the bottom row too; Cancel goes back, Leave leaves', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom({ host: 'u2' })
  const send = vi.fn(expectWire)
  lounge.send = send
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Leave room' }))
  const row = screen.getByRole('group', { name: 'Leave the room' })
  expect(within(row).getByText('Leave the room?')).toBeTruthy()
  expect(send).not.toHaveBeenCalled()
  fireEvent.click(within(row).getByRole('button', { name: 'Cancel' }))
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Leave room' }))
  fireEvent.click(screen.getByRole('button', { name: 'Leave room' }))
  fireEvent.click(screen.getByRole('button', { name: 'Leave' }))
  expect(send).toHaveBeenCalledWith({ t: 'leave' })
})

test('a guest has Settings (read-only room settings, own device settings) and no member menu; the host edits the settings and acts on a member from its row', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom({ host: 'u2' }) })
  open()
  await screen.findByRole('button', { name: 'Leave room' })
  fireEvent.click(screen.getByRole('button', { name: 'Settings' }))
  expect(screen.getByRole('switch', { name: 'Speed up or slow down to catch up' })).toBeEnabled()
  expect(screen.getByRole('textbox', { name: 'Name' })).toHaveAttribute('readonly')
  fireEvent.click(screen.getByRole('button', { name: 'Back' }))
  expect(screen.queryByRole('button', { name: /Actions$/ })).toBeNull() // a plain member's tap on a row does nothing
  cleanup()

  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = inRoom()
  const send = vi.fn(expectWire)
  lounge.send = send
  mount(<LoungeWidget />, { lounge })
  open()
  // The host taps Sam's row: Make host and Remove from room (which asks first).
  fireEvent.click(await screen.findByRole('button', { name: /^Sam, .*Actions$/ }))
  expect(screen.getByRole('menuitem', { name: 'Make host' })).toBeInTheDocument()
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove from room' }))
  const confirm = await screen.findByRole('alertdialog', { name: 'Remove Sam?' })
  expect(send).not.toHaveBeenCalledWith({ t: 'kick', member: 'u2:d2' })
  fireEvent.click(within(confirm).getByRole('button', { name: 'Remove from room' }))
  expect(send).toHaveBeenCalledWith({ t: 'kick', member: 'u2:d2' })
  fireEvent.click(screen.getByRole('button', { name: /^Sam, .*Actions$/ }))
  fireEvent.click(screen.getByRole('menuitem', { name: 'Make host' }))
  expect(send).toHaveBeenCalledWith({ t: 'transfer', member: 'u2:d2' })
  expect(screen.queryByRole('button', { name: /^Alex, .*Actions$/ })).toBeNull() // not for yourself

  fireEvent.click(screen.getByRole('button', { name: 'Settings' }))
  expect(screen.queryByText('Only the host can change these.')).toBeNull()
  expect(screen.queryByRole('list', { name: /members/i })).toBeNull() // no Members section in Settings
  fireEvent.click(screen.getByRole('switch', { name: 'Play the next episode' }))
  expect(send).toHaveBeenCalledWith({ t: 'set_settings', auto_next: true })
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
  expect(screen.getByText("Can't open this title")).toBeTruthy()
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

test('every setting sends a flat set_settings with only its own field: value menus, the name, the stepper', async () => {
  const lounge = inRoom()
  const send = vi.fn(expectWire)
  lounge.send = send
  await openSettings(lounge)
  const choose = (row: RegExp, item: string) => {
    fireEvent.click(screen.getByRole('button', { name: row }))
    fireEvent.click(screen.getByRole('menuitemradio', { name: item }))
  }
  choose(/^Who controls playback: Everyone$/, 'Host only')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', control: 'host' })
  choose(/^When someone stalls: Pause once$/, 'Never pause')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', stall_policy: 'never' })
  choose(/^Who can join: Open$/, 'Hidden')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', access: 'hidden' })
  const name = screen.getByRole('textbox', { name: 'Name' })
  fireEvent.change(name, { target: { value: '  Night in  ' } })
  fireEvent.keyDown(name, { key: 'Enter' })
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', name: 'Night in' })
  const limit = screen.getByRole('group', { name: 'Member limit' })
  fireEvent.click(within(limit).getByRole('button', { name: 'Increase member limit' }))
  fireEvent.click(within(limit).getByRole('button', { name: 'Increase member limit' }))
  expect(limit).toHaveTextContent('10')
  await waitFor(() => expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', max_members: 10 }))
  choose(/^Wait for slow members: 10 s$/, '20 s')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', gate_timeout_ms: 20_000 })
  for (const [frame] of send.mock.calls) expect(frame).not.toHaveProperty('settings')
  // Each group says what its choice does.
  expect(screen.getByRole('region', { name: 'Joining' })).toHaveTextContent('Anyone with access can join.')
})

test('the acting host hands the acting role on from the member row, and cannot remove or replace the host', async () => {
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
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge })
  open()
  fireEvent.click(await screen.findByRole('button', { name: /^Kim, .*Actions$/ }))
  expect(screen.queryByRole('menuitem', { name: 'Make host' })).toBeNull()
  fireEvent.click(screen.getByRole('menuitem', { name: 'Make acting host' }))
  expect(send).toHaveBeenCalledWith({ t: 'transfer_acting', member: 'u3:d3' })
  expect(screen.queryByRole('button', { name: /^Sam, .*Actions$/ })).toBeNull() // no Remove for the host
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
  // The bottom row asks in place: no dialog opens.
  const row = screen.getByRole('group', { name: 'End the room' })
  expect(within(row).getByText('End for everyone?')).toBeTruthy()
  expect(screen.queryByRole('alertdialog')).toBeNull()
  expect(document.activeElement).toBe(within(row).getByRole('button', { name: 'Cancel' }))
  expect(lounge.send).not.toHaveBeenCalled()
  fireEvent.click(within(row).getByRole('button', { name: 'End room' }))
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
  expect(screen.queryByRole('group', { name: 'End the room' })).toBeNull()
  // Focus goes back to the End room button.
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'End room' }))

  // Esc goes back too, and keeps the panel open.
  fireEvent.click(screen.getByRole('button', { name: 'End room' }))
  fireEvent.keyDown(screen.getByRole('button', { name: 'Cancel' }), { key: 'Escape' })
  expect(screen.queryByRole('group', { name: 'End the room' })).toBeNull()
  expect(screen.getByRole('button', { name: 'Invite' })).toBeTruthy()
  expect(lounge.send).not.toHaveBeenCalled()
})

/* ---- the pill ---- */

const pill = () => document.querySelector('.lg-pill') as HTMLElement

test('the pill: out of a room it is the round icon button', () => {
  api({})
  mount(<LoungeWidget />)
  expect(pill().getAttribute('data-state')).toBe('out')
  expect(pill().querySelector('.lg-txt')).toBeNull()
  expect(screen.getByRole('button', { name: 'Lounge Rooms' })).toBeTruthy()
})

test('the pill: playing shows the moving bars and the short title; paused shows a pause mark', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: { id: 'm1', title: 'SPY x FAMILY S01E04 - The School', kind: 'episode' } } })
  mount(<LoungeWidget />, { lounge: inRoom({ phase: 'playing' }) })
  expect(pill().getAttribute('data-state')).toBe('playing')
  expect(pill().querySelectorAll('.lg-bars i')).toHaveLength(3)
  await waitFor(() => expect(pill().querySelector('.lg-marq')!.textContent).toBe('SPY x FAMILY · S1 E4'))
  cleanup()
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom({ phase: 'paused' }) })
  expect(pill().getAttribute('data-state')).toBe('paused')
  expect(pill().querySelector('.lg-bars')).toBeNull()
  expect(pill().querySelector('.lg-status svg')).toBeTruthy()
  await waitFor(() => expect(pill().querySelector('.lg-marq')!.textContent).toBe('Dune'))
})

test('the pill: with no title it shows the room name and no status', () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night' } })
  mount(<LoungeWidget />, { lounge: inRoom(idle) })
  expect(pill().getAttribute('data-state')).toBe('idle')
  expect(pill().querySelector('.lg-marq')!.textContent).toBe('Movie night')
  expect(pill().querySelector('.lg-status')!.childElementCount).toBe(0)
})

test('the pill: up to two avatars, then +N, and an amber ring on a member who cannot play', () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const lounge = makeLounge({
    room: makeRoom(), memberId: 'u1:d1',
    members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam', cant_play: 'no_codec' }), makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' }), makeMember({ id: 'u4:d4', user_id: 'u4', name: 'Lee' })],
  })
  mount(<LoungeWidget />, { lounge })
  const avs = pill().querySelectorAll('.lg-av')
  expect(avs).toHaveLength(2)
  expect(avs[0]!.getAttribute('data-ring')).toBe('true')
  expect(avs[1]!.getAttribute('data-ring')).toBeNull()
  expect(pill().querySelector('.lg-more')!.textContent).toBe('+1')
})

test('the pill: Needs you shows the amber edge, who started what and a Join button, with no drop-down card', () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const notice = { notice: { item: 'm2', title: 'Heat', by: 'Sam' }, join: vi.fn() }
  mount(<NoticeContext.Provider value={notice}><LoungeWidget /></NoticeContext.Provider>, { lounge: inRoom() })
  expect(pill().getAttribute('data-needs')).toBe('true')
  expect(pill().querySelector('.lg-marq')!.textContent).toBe('Sam started Heat')
  expect(screen.getByRole('button', { name: /needs you/ })).toBeTruthy()
  expect(screen.queryByRole('region', { name: 'Lounge Room' })).toBeNull()
  const joins = screen.getAllByRole('button', { name: 'Join' })
  expect(joins).toHaveLength(1)
  fireEvent.click(joins[0]!)
  expect(notice.join).toHaveBeenCalled()
})

test("the pill shows the show's poster for an episode, not the episode still", async () => {
  api({
    '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: { id: 'm1', title: 'SPY x FAMILY S01E04 - The School', kind: 'episode' } },
    '/episodes/m1': { id: 'm1', series_id: 's1', thumb_url: '/images/episodes/m1/thumb', runtime_s: 1440, files: [{ id: 'f1', duration_ms: 1_400_000 }] },
  })
  mount(<LoungeWidget />, { lounge: inRoom() })
  await waitFor(() => expect(pill().querySelector('.lg-still img')?.getAttribute('src')).toContain('/images/series/s1/poster'))
})

test('the pill: text wider than the pill scrolls, and the full text is the tooltip', async () => {
  const width = (el: HTMLElement) => (el.classList.contains('lg-marq') ? 520 : 0)
  const client = (el: HTMLElement) => (el.classList.contains('lg-txt') ? 180 : 0)
  const ow = vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockImplementation(function (this: HTMLElement) { return width(this) })
  const cw = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockImplementation(function (this: HTMLElement) { return client(this) })
  const long = 'The Extremely Long Title Of A Film That Will Not Fit'
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: { id: 'm1', title: long, kind: 'movie' } } })
  mount(<LoungeWidget />, { lounge: inRoom() })
  await waitFor(() => expect(pill().getAttribute('data-marquee')).toBe('true'))
  expect(pill().style.getPropertyValue('--lg-shift')).toBe('-340px')
  expect(screen.getByRole('button', { name: /^Lounge Room/ }).getAttribute('title')).toBe(long)
  ow.mockRestore()
  cw.mockRestore()
})

/* ---- the invite view ---- */

test('invite: Copy invite link copies the join address, and the code has its own copy button', async () => {
  const writeText = vi.fn(async () => {})
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
  await openInvite(inRoom())
  fireEvent.click(screen.getByRole('button', { name: 'Copy invite link' }))
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(`${location.origin}${location.pathname}${location.search}#/lounge/C`))
  fireEvent.click(screen.getByRole('button', { name: 'Copy code' }))
  await waitFor(() => expect(writeText).toHaveBeenLastCalledWith('C'))
  expect(screen.getByRole('list', { name: 'People' })).toBeTruthy()
})

test('invite: a member gets the link and the code, but no people to invite', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref }, '/lounges/r1/invitable': people })
  mount(<LoungeWidget />, { lounge: inRoom({ host: 'u2' }), session: { entered: { id: 'r1' } } })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Invite' }))
  expect(await screen.findByRole('button', { name: 'Copy invite link' })).toBeTruthy()
  expect(screen.getByText('C')).toBeTruthy()
  expect(screen.queryByRole('list', { name: 'People' })).toBeNull()
})

test('inviteLink builds an absolute address to the join page', () => {
  expect(inviteLink('AB CD', { origin: 'https://x.test', pathname: '/app/', search: '' })).toBe('https://x.test/app/#/lounge/AB%20CD')
})

test('on a phone the panel is a bottom drawer: it has a grab bar, and the close button and the backdrop close it', async () => {
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  api({ '/lounges': { items: [entry()] }, '/lounges/current': null })
  mount(<LoungeWidget />)
  open()
  const sheet = await screen.findByRole('dialog', { name: 'Lounge Rooms' })
  expect(sheet.querySelector('.drawer-bottom .drawer-grab')).not.toBeNull()
  expect(sheet.querySelector('.drawer-head button')).toHaveAccessibleName('Close')
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Lounge Rooms' })).toBeNull())
  open()
  await screen.findByRole('dialog', { name: 'Lounge Rooms' })
  const backdrop = document.querySelector('.drawer-backdrop')!
  fireEvent.pointerDown(backdrop)
  fireEvent.click(backdrop)
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Lounge Rooms' })).toBeNull())
})

test('on a phone in a room the drawer header has the room name, and Settings at the right for every member', async () => {
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  api({ '/lounges/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom() })
  open()
  const sheet = await screen.findByRole('dialog', { name: 'Movie night' })
  const head = sheet.querySelector<HTMLElement>('.drawer-head')!
  expect(head.querySelector('button')).toHaveAccessibleName('Close')
  const settings = within(head.querySelector<HTMLElement>('.drawer-head-end')!).getByRole('button', { name: 'Settings' })
  expect(sheet.querySelectorAll('[aria-label="Settings"]')).toHaveLength(1) // not also in the body
  fireEvent.click(settings)
  await waitFor(() => expect(within(head).getByRole('button', { name: 'Back' })).toBeInTheDocument())
  expect(screen.getByRole('dialog', { name: 'Room settings' })).toBeInTheDocument()
  expect(settings.querySelector('svg')?.outerHTML).toBe(renderToStaticMarkup(<SlidersIcon />)) // the shared settings icon
  cleanup()
  mount(<LoungeWidget />, { lounge: inRoom({ host: 'u2' }) })
  open()
  const other = await screen.findByRole('dialog', { name: 'Movie night' })
  expect(within(other).getByRole('button', { name: 'Settings' })).toBeInTheDocument()
})

test('invite, as a guest: the search field is there but off, and the link and code can still be copied', async () => {
  api({ '/lounges/current': { id: 'r1', code: 'ABCD-1234', name: 'Movie night', item: ref } })
  mount(<LoungeWidget />, { lounge: inRoom({}, { id: 'u2:d2', user_id: 'u2', name: 'Sam' }, { memberId: 'u2:d2' }), session: { entered: { id: 'r1' } } })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Invite' }))
  const field = await screen.findByRole('textbox', { name: 'Find people to invite' })
  expect((field as HTMLInputElement).disabled).toBe(true)
  expect(screen.queryByRole('list', { name: 'People' })).toBeNull()
  expect(await screen.findByRole('button', { name: 'Copy invite link' })).toBeTruthy()
})
