import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { ToastProvider } from '@kow/shared'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { WatchTogetherWidget } from './WatchTogetherWidget'
import { WatchTogetherContext, type WatchTogether } from './useWatchTogether'
import { SessionContext, type WatchTogetherSession } from './session'
import { expectWire, makeWatchTogether, makeMember, makeRoom } from './testing'
import { NoticeContext } from './WatchTogetherBridge'
import { OpenItemContext } from '../player/context'
import { watchTogetherPrefs, setWatchTogetherPrefs } from './prefs'
import { RoomClock, rateState, syncMeterOffset, syncZone } from './RoomClock'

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

function mount(ui: ReactNode, o: { watchTogether?: WatchTogether | null; session?: Partial<WatchTogetherSession>; openItem?: string | null } = {}) {
  const session: WatchTogetherSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn(), ...o.session }
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
<ToastProvider>
      <OpenItemContext.Provider value={o.openItem ?? null}>
        <SessionContext.Provider value={session}>
          <WatchTogetherContext.Provider value={o.watchTogether ?? null}>{ui}</WatchTogetherContext.Provider>
        </SessionContext.Provider>
      </OpenItemContext.Provider>
    </ToastProvider>
</QueryClientProvider>,
  )
  return session
}

const open = () => fireEvent.click(screen.getByRole('button', { name: /^Watch Together/ }))

const inRoom = (room = {}, me = {}, extra: Partial<WatchTogether> = {}) => makeWatchTogether({
  room: makeRoom(room), memberId: 'u1:d1', members: [makeMember(me), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })], ...extra,
})

test('not in a room: the name is sent when typed, and still no title', async () => {
  const fetchMock = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => init?.method === 'POST' ? json({ id: 'r9', code: 'C', name: 'Fun' }, 201) : json({ items: [] }))
  vi.stubGlobal('fetch', fetchMock)
  mount(<WatchTogetherWidget variant="player" />)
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
  mount(<WatchTogetherWidget variant="player" />)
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

test('after the host stopped the video, the panel shows the room title and who stopped it without the empty placeholder', async () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night' } })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether: inRoom({ ...idle, host: 'u2' }, {}, { stoppedBy: 'Sam' }), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByRole('heading', { level: 2, name: 'Movie night' })).toBeTruthy()
  expect(screen.getByText('Sam stopped the video')).toBeTruthy()
  expect(screen.queryByText('No title yet')).toBeNull()
})

test('a locked room asks for the code before it joins', async () => {
  api({ '/watch-together/rooms': { items: [entry({ id: 'r2', name: 'Locked', join: 'locked', item: undefined })] } })
  const session = mount(<WatchTogetherWidget variant="player" />)
  open()
  fireEvent.click(await screen.findByRole('button', { name: /^Join Locked/ }))
  expect(session.enter).not.toHaveBeenCalled()
  fireEvent.change(screen.getByLabelText('Code for Locked'), { target: { value: 'ABCD-1234' } })
  fireEvent.submit(screen.getByLabelText('Code for Locked').closest('form')!)
  expect(session.enter).toHaveBeenCalledWith({ id: 'r2', code: 'ABCD-1234' })
})

test('an episode card shows the show, then the season, episode and title, and the time left', async () => {
  api({
    '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: { id: 'm1', title: 'SPY x FAMILY S01E04 - The School', kind: 'episode' } },
    '/episodes/m1': { id: 'm1', series_id: 's1', runtime_s: 1440, files: [{ id: 'f1', duration_ms: 1_400_000 }] },
  })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether: inRoom({ position_ms: 60_000 }), session: { entered: { id: 'r1' } } })
  open()
  expect(await screen.findByText('SPY x FAMILY', { selector: '.wt-now-show' })).toBeTruthy()
  expect(screen.getByText('S1 · E4 · The School')).toBeTruthy()
  expect(await screen.findByText('22:20 left')).toBeTruthy()
  expect(screen.getByText('1:00')).toBeTruthy()
})

test('a member row shows Idle with a grey dot, and a member being waited for has an amber dot', async () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const watchTogether = makeWatchTogether({
    room: makeRoom({ phase: 'waiting', waiting_on: ['u3:d3'] }), memberId: 'u1:d1',
    members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam', watching: false }), makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' })],
  })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether })
  open()
  await screen.findByText('Dune', { selector: '.wt-now-show' })
  const rows = [...screen.getByRole('list', { name: 'Members' }).querySelectorAll('li')]
  expect(rows[1]!.textContent).toContain('Idle')
  expect(rows[1]!.querySelector('.wt-dot')!.getAttribute('data-dot')).toBe('quiet')
  expect(rows[2]!.textContent).toContain('Being waited for')
  expect(rows[2]!.querySelector('.wt-dot')!.getAttribute('data-dot')).toBe('warn')
  expect(rows[0]!.querySelector('.wt-dot')!.getAttribute('data-dot')).toBe('sync')
})

test('leave sends leave and exits; the host gets Cancel, Leave, and End room from the single Leave icon', async () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const watchTogether = inRoom()
  const send = vi.fn(expectWire)
  watchTogether.send = send
  const session = mount(<WatchTogetherWidget variant="player" />, { watchTogether })
  open()
  expect(screen.queryByRole('button', { name: 'End room' })).toBeNull()
  fireEvent.click(await screen.findByRole('button', { name: 'Leave room' }))
  const group = screen.getByRole('group', { name: 'Leave the room' })
  expect(within(group).getByText('Sam becomes host if you leave.')).toBeTruthy()
  expect(within(group).getByRole('button', { name: 'Cancel' })).toBeTruthy()
  expect(within(group).getByRole('button', { name: 'End room' })).toBeTruthy()
  expect(send).not.toHaveBeenCalled()
  fireEvent.click(within(group).getByRole('button', { name: 'Leave' }))
  expect(send).toHaveBeenCalledWith({ t: 'leave' })
  expect(session.exit).toHaveBeenCalled()
})

test('the acting host can change settings but not remove the host', async () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const watchTogether = inRoom({ host: 'u2', acting_host: 'u1:d1' })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Settings' }))
  expect(screen.queryByText('Only the host can change these.')).toBeNull()
  expect(screen.queryByRole('button', { name: 'Remove Sam' })).toBeNull()
})

const people = { items: [{ id: 'u5', name: 'Kim', own_access: true }, { id: 'u6', name: 'Sam Lee', own_access: false }] }
async function openInvite(watchTogether: WatchTogether) {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref }, '/watch-together/rooms/r1/invitable': people })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether, session: { entered: { id: 'r1' } } })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Invite' }))
  await screen.findByText('Kim')
}

test('inviting someone with access sends invite only', async () => {
  const watchTogether = inRoom()
  watchTogether.send = vi.fn(expectWire)
  await openInvite(watchTogether)
  fireEvent.click(screen.getByRole('button', { name: 'Invite Kim' }))
  expect(watchTogether.send).toHaveBeenCalledTimes(1)
  expect(watchTogether.send).toHaveBeenCalledWith({ t: 'invite', user_ids: ['u5'] })
})

test('inviting someone without access asks, then sends invite and share', async () => {
  const watchTogether = inRoom()
  watchTogether.send = vi.fn(expectWire)
  await openInvite(watchTogether)
  fireEvent.click(screen.getByRole('button', { name: 'Invite Sam Lee' }))
  expect(screen.getByText("Sam Lee can't access this title. Share it for this room?")).toBeTruthy()
  expect(watchTogether.send).not.toHaveBeenCalled()
  fireEvent.click(screen.getByRole('button', { name: 'Share' }))
  expect(watchTogether.send).toHaveBeenNthCalledWith(1, { t: 'invite', user_ids: ['u6'] })
  expect(watchTogether.send).toHaveBeenNthCalledWith(2, { t: 'share', user_ids: ['u6'] })
})

test('declining the share sends nothing', async () => {
  const watchTogether = inRoom()
  watchTogether.send = vi.fn(expectWire)
  await openInvite(watchTogether)
  fireEvent.click(screen.getByRole('button', { name: 'Invite Sam Lee' }))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(watchTogether.send).not.toHaveBeenCalled()
})

test('an empty list says no one is left to invite', async () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref }, '/watch-together/rooms/r1/invitable': { items: [] } })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether: inRoom(), session: { entered: { id: 'r1' } } })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Invite' }))
  expect(await screen.findByText('No one to invite.')).toBeTruthy()
})

async function openSettings(watchTogether: WatchTogether) {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Settings' }))
}

test('every setting sends a flat set_settings with only its own field: value menus, the name, the stepper', async () => {
  const watchTogether = inRoom()
  const send = vi.fn(expectWire)
  watchTogether.send = send
  await openSettings(watchTogether)
  const choose = (row: RegExp, item: string) => {
    fireEvent.click(screen.getByRole('button', { name: row }))
    fireEvent.click(screen.getByRole('menuitemradio', { name: item }))
  }
  // Room tab is active by default (Room name, Who Can Join, Member Limit).
  choose(/^Who Can Join: Open$/, 'Hidden')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', access: 'hidden' })
  const name = screen.getByRole('textbox', { name: 'Name' })
  fireEvent.change(name, { target: { value: '  Night in  ' } })
  fireEvent.keyDown(name, { key: 'Enter' })
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', name: 'Night in' })
  const limit = screen.getByRole('group', { name: 'Member Limit' })
  fireEvent.click(within(limit).getByRole('button', { name: 'Increase member limit' }))
  fireEvent.click(within(limit).getByRole('button', { name: 'Increase member limit' }))
  expect(limit).toHaveTextContent('10')
  await waitFor(() => expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', max_members: 10 }))
  // Room tab does not repeat the "Room" heading inside the body; Joining keeps its subheading.
  expect(screen.queryByRole('heading', { name: 'Room' })).toBeNull()
  expect(screen.getByRole('region', { name: 'Joining' })).toHaveTextContent('Anyone with access can join.')

  // Switch to Playback tab on the left icon rail (no duplicate "Playback" heading).
  fireEvent.click(screen.getByRole('tab', { name: 'Playback' }))
  expect(screen.queryByRole('heading', { name: 'Playback' })).toBeNull()
  choose(/^Who Controls Playback: Everyone$/, 'Host only')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', control: 'host' })
  choose(/^When Someone Stalls: Pause once$/, 'Never pause')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', stall_policy: 'never' })
  choose(/^Who Can Add Titles: Ask the host$/, 'Anyone adds')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', queue_adds: 'anyone' })

  // Playback also holds Waiting, a room rule.
  choose(/^Wait for Slow Members: 10 s$/, '20 s')
  expect(send).toHaveBeenLastCalledWith({ t: 'set_settings', gate_timeout_ms: 20_000 })
  for (const [frame] of send.mock.calls) expect(frame).not.toHaveProperty('settings')

  // Keyboard arrow moves from Playback to Device: this device's own settings, with Debug in it.
  const tablist = screen.getByRole('tablist', { name: 'Room Settings sections' })
  fireEvent.keyDown(tablist, { key: 'ArrowDown' })
  expect(screen.getByRole('tab', { name: 'Device' })).toHaveAttribute('aria-selected', 'true')
  fireEvent.click(screen.getByRole('switch', { name: 'Smooth Catch-Up' }))
  expect(watchTogetherPrefs().nudge).toBe(false)
  setWatchTogetherPrefs({ nudge: true })
  fireEvent.click(screen.getByRole('switch', { name: 'Show Sync Meter' }))
  expect(watchTogetherPrefs().showSyncMeter).toBe(true)
  setWatchTogetherPrefs({ showSyncMeter: false })
})

test('RoomClock sync meter encodes dragging/rushing thresholds and speed-up/slow-down rate', () => {
  expect(syncMeterOffset(0)).toBe(0)
  expect(syncMeterOffset(-100)).toBeCloseTo(-0.45)
  expect(syncMeterOffset(100)).toBeCloseTo(0.45)
  expect(syncMeterOffset(-2000)).toBe(-1)
  expect(syncMeterOffset(5000)).toBe(1)
  expect(syncZone(20, 1)).toBe('sync')
  expect(syncZone(-150, 1)).toBe('nudge')
  expect(syncZone(10, 1.04)).toBe('nudge')
  expect(syncZone(2000, 1)).toBe('hard')
  expect(rateState(1.04)).toBe('fast')
  expect(rateState(0.96)).toBe('slow')
  expect(rateState(1)).toBe('normal')

  setWatchTogetherPrefs({ showRoomTime: true, showSyncMeter: true, showDelta: true, timePlace: 'player' })
  try {
    const watchTogether = inRoom({}, {}, { syncSample: () => ({ roomMs: 96_000, localMs: 95_800, rate: 1.04 }) })
    mount(<RoomClock place="player" />, { watchTogether })
    expect(document.querySelector('.wt-sync')?.getAttribute('data-zone')).toBe('nudge')
    expect(document.querySelector('.wt-sync-rate')?.getAttribute('data-rate')).toBe('fast')
    expect(document.querySelector('.wt-sync-rate')?.textContent).toBe('▲1.04×')
    expect(document.querySelector('.wt-clock-room')?.textContent).toBe('Room 1:36')
    expect(document.querySelector('.wt-clock-delta')?.textContent).toBe('−200 ms')
  } finally {
    setWatchTogetherPrefs({ showRoomTime: false, showSyncMeter: false, showDelta: false, timePlace: 'player' })
  }
})

test('the acting host hands the acting role on from the member row, and cannot remove or replace the host', async () => {
  const watchTogether = makeWatchTogether({
    room: makeRoom({ host: 'u2', acting_host: 'u1:d1' }),
    memberId: 'u1:d1',
    members: [
      makeMember(),
      makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam', connected: false }),
      makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' }),
    ],
  })
  const send = vi.fn(expectWire)
  watchTogether.send = send
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether })
  open()
  fireEvent.click(await screen.findByRole('button', { name: /^Kim, .*Actions$/ }))
  expect(screen.queryByRole('menuitem', { name: 'Make host' })).toBeNull()
  fireEvent.click(screen.getByRole('menuitem', { name: 'Make acting host' }))
  expect(send).toHaveBeenCalledWith({ t: 'transfer_acting', member: 'u3:d3' })
  expect(screen.queryByRole('button', { name: /^Sam, .*Actions$/ })).toBeNull() // no Remove for the host
})

test('host can cancel exit or end the entire room from the Leave prompt', async () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const watchTogether = inRoom()
  const send = vi.fn(expectWire)
  watchTogether.send = send
  mount(<WatchTogetherWidget variant="player" />, { watchTogether })
  open()
  fireEvent.click(await screen.findByRole('button', { name: 'Leave room' }))
  fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
  expect(send).not.toHaveBeenCalled()
  expect(screen.queryByRole('group', { name: 'Leave the room' })).toBeNull()
  // Focus goes back to the Leave room button.
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Leave room' }))

  // Esc goes back too, and keeps the panel open.
  fireEvent.click(screen.getByRole('button', { name: 'Leave room' }))
  fireEvent.keyDown(screen.getByRole('button', { name: 'Cancel' }), { key: 'Escape' })
  expect(screen.queryByRole('group', { name: 'Leave the room' })).toBeNull()
  expect(screen.getByRole('button', { name: 'Invite' })).toBeTruthy()
  expect(send).not.toHaveBeenCalled()

  // Choosing End room sends end for everyone.
  fireEvent.click(screen.getByRole('button', { name: 'Leave room' }))
  fireEvent.click(screen.getByRole('button', { name: 'End room' }))
  expect(send).toHaveBeenCalledWith({ t: 'end' })
})

/* ---- the pill ---- */

const pill = () => document.querySelector('.wt-pill') as HTMLElement

test('the pill: up to two avatars, then +N, and an amber ring on a member who cannot play', () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const watchTogether = makeWatchTogether({
    room: makeRoom(), memberId: 'u1:d1',
    members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam', cant_play: 'no_codec' }), makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' }), makeMember({ id: 'u4:d4', user_id: 'u4', name: 'Lee' })],
  })
  mount(<WatchTogetherWidget />, { watchTogether })
  const avs = pill().querySelectorAll('.wt-av')
  expect(avs).toHaveLength(2)
  expect(avs[0]!.getAttribute('data-ring')).toBe('true')
  expect(avs[1]!.getAttribute('data-ring')).toBeNull()
  expect(pill().querySelector('.wt-more')!.textContent).toBe('+1')
})

test('the pill: Needs you shows the amber edge, who started what and a Join button, with no drop-down card', () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const notice = { notice: { item: 'm2', title: 'Heat', by: 'Sam' }, join: vi.fn() }
  mount(<NoticeContext.Provider value={notice}><WatchTogetherWidget /></NoticeContext.Provider>, { watchTogether: inRoom() })
  expect(pill().getAttribute('data-needs')).toBe('true')
  expect(pill().querySelector('.wt-marq')!.textContent).toBe('Sam started Heat')
  expect(screen.getByRole('button', { name: /needs you/ })).toBeTruthy()
  expect(screen.queryByRole('region', { name: 'Room' })).toBeNull()
  const joins = screen.getAllByRole('button', { name: 'Join' })
  expect(joins).toHaveLength(1)
  fireEvent.click(joins[0]!)
  expect(notice.join).toHaveBeenCalled()
})

/* ---- the invite view ---- */

test('invite: Copy invite link copies the join address, and the code has its own copy button', async () => {
  const writeText = vi.fn(async () => {})
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
  await openInvite(inRoom())
  fireEvent.click(screen.getByRole('button', { name: 'Copy invite link' }))
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(`${location.origin}${location.pathname}${location.search}#/watch-together/C`))
  fireEvent.click(screen.getByRole('button', { name: 'Copy code' }))
  await waitFor(() => expect(writeText).toHaveBeenLastCalledWith('C'))
  expect(screen.getByRole('list', { name: 'People' })).toBeTruthy()
})

test('on a phone the panel is a bottom drawer: it has a grab bar, and the close button and the backdrop close it', async () => {
  vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: query.includes('max-width'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))
  api({ '/watch-together/rooms': { items: [entry()] }, '/watch-together/rooms/current': null })
  mount(<WatchTogetherWidget />)
  open()
  const sheet = await screen.findByRole('dialog', { name: 'Watch Together' })
  expect(sheet.querySelector('.drawer-bottom .drawer-grab')).not.toBeNull()
  expect(sheet.querySelector('.drawer-head button')).toHaveAccessibleName('Close')
  fireEvent.click(screen.getByRole('button', { name: 'Close' }))
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Watch Together' })).toBeNull())
  open()
  await screen.findByRole('dialog', { name: 'Watch Together' })
  const backdrop = document.querySelector('.drawer-backdrop')!
  fireEvent.pointerDown(backdrop)
  fireEvent.click(backdrop)
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Watch Together' })).toBeNull())
})

test('host crown sits next to host name and state text marks sync vs behind', async () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const watchTogether = makeWatchTogether({
    room: makeRoom({ host: 'u1' }),
    memberId: 'u1:d1',
    members: [makeMember({ id: 'u1:d1', user_id: 'u1', name: 'Admin' }), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam', stalled: true })],
  })
  mount(<WatchTogetherWidget variant="player" />, { watchTogether })
  open()
  const rows = [...(await screen.findByRole('list', { name: 'Members' })).querySelectorAll('li')]
  const nameWrap = rows[0]!.querySelector('.wt-name-wrap')!
  expect(nameWrap).toHaveTextContent('Admin')
  expect(within(nameWrap as HTMLElement).getByRole('img', { name: 'Host' })).toBeTruthy()
  expect(rows[0]!.querySelector('.wt-state-text')!.getAttribute('data-mark')).toBe('sync')
  expect(rows[1]!.querySelector('.wt-state-text')!.getAttribute('data-mark')).toBe('behind')
})

test('player variant: renders member faces pill and hides now-playing card when watching the room item', async () => {
  api({ '/watch-together/rooms/current': { id: 'r1', code: 'C', name: 'Movie night', item: ref } })
  const watchTogether = inRoom()
  mount(<WatchTogetherWidget variant="player" />, { watchTogether, openItem: 'm1' })
  const trigger = screen.getByRole('button', { name: /^Watch Together/ })
  expect(trigger.classList.contains('wt-player-pill')).toBe(true)
  expect(trigger.querySelectorAll('.pl-member')).toHaveLength(2)
  fireEvent.click(trigger)
  await screen.findByRole('list', { name: 'Members' })
  expect(document.querySelector('.wt-now')).toBeNull()

  cleanup()
  mount(<WatchTogetherWidget variant="player" />, { watchTogether, openItem: 'other-movie' })
  fireEvent.click(screen.getByRole('button', { name: /^Watch Together/ }))
  expect(await screen.findByText('Dune', { selector: '.wt-now-show' })).toBeTruthy()

  cleanup()
  mount(<WatchTogetherWidget variant="player" />)
  const iconBtn = screen.getByRole('button', { name: 'Watch Together' })
  expect(iconBtn.classList.contains('wt-player-pill')).toBe(false)
})
