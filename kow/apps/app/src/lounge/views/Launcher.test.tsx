import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter, useLocation } from 'react-router'
import { LoungeWidget } from '../LoungeWidget'
import { LoungeContext, type Lounge } from '../useLounge'
import { SessionContext, type LoungeSession } from '../session'
import { makeLounge, makeMember, makeRoom } from '../testing'
import { PlayContext, type PlayFn } from '../../player/context'

afterEach(() => { cleanup(); vi.unstubAllGlobals() })

const json = (body: unknown) => new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })
const entry = (n: number, o: object = {}) => ({ id: `r${n}`, name: `Room ${n}`, host: { id: 'u1', name: 'Alex' }, member_count: 2, members: [], join: 'open', full: false, item: { id: 'm1', title: 'Dune', kind: 'movie' }, ...o })

function Where() { const l = useLocation(); return <output data-testid="where">{l.pathname}{l.search}</output> }

function mount(lounge: Lounge | null, rooms: unknown[] = [], play: PlayFn = () => {}) {
  vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL) => {
    const path = String(input).replace(/^.*\/api\/v1/, '')
    return json(path === '/lounges' ? { items: rooms } : { items: [] })
  }))
  const session: LoungeSession = { entered: null, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter initialEntries={['/home']}>
        <SessionContext.Provider value={session}>
          <PlayContext.Provider value={play}><LoungeContext.Provider value={lounge}><LoungeWidget /><Where /></LoungeContext.Provider></PlayContext.Provider>
        </SessionContext.Provider>
      </MemoryRouter>
    </QueryClientProvider>,
  )
  fireEvent.click(screen.getByRole('button', { name: /^Lounge Room/ }))
  return session
}

test('the header menu outside a room: what a Lounge Room is, three open rooms to read, and Open Lounge Rooms', async () => {
  const session = mount(null, [entry(1), entry(2, { join: 'locked' }), entry(3), entry(4)])
  expect(await screen.findByText('Room 1')).toBeTruthy()
  expect(screen.queryByText(/^Watch a title with other people/)).toBeNull() // no description: the page has it
  expect(screen.getByText('Open now · 4')).toBeTruthy()
  expect(screen.getByText('Room 3')).toBeTruthy()
  expect(screen.queryByText('Room 4')).toBeNull()
  expect(screen.getByText('and 1 more')).toBeTruthy()
  // Information only: the rooms are joined, and rooms are made, on the Lounge page.
  expect(screen.queryByRole('button', { name: /^Join/ })).toBeNull()
  expect(screen.queryByRole('button', { name: 'Create room' })).toBeNull()
  expect(screen.queryByRole('textbox')).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /^Open Lounge Rooms/ }))
  expect(screen.getByTestId('where').textContent).toBe('/lounge')
  expect(session.enter).not.toHaveBeenCalled()
})

test('the header menu outside a room with no open rooms says so and still opens the page', async () => {
  mount(null)
  expect(await screen.findByText('No open rooms right now.')).toBeTruthy()
  fireEvent.click(screen.getByRole('button', { name: /^Open Lounge Rooms/ }))
  expect(screen.getByTestId('where').textContent).toBe('/lounge')
})

test('the header menu in a room: who is here, the host, what plays and who needs attention, then Open room only', () => {
  const lounge = makeLounge({
    room: makeRoom({ phase: 'playing', rev: 7 }), memberId: 'u1:d1',
    members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Jo', gate: 'joining' })],
  })
  mount(lounge)
  expect(screen.getByText('You are the host')).toBeTruthy()
  expect(screen.getByText(/^Playing · /)).toBeTruthy()
  expect(screen.getByRole('img', { name: '2 in the room' })).toBeTruthy()
  expect(screen.getByText('Jo is catching up')).toBeTruthy()
  // No room work in the menu: the page has Play and Pause, Invite and Leave.
  for (const name of ['Pause', 'Play', 'Leave', 'Leave room', 'Copy invite link', 'Watch']) expect(screen.queryByRole('button', { name })).toBeNull()
  fireEvent.click(screen.getByRole('button', { name: /^Open room/ }))
  expect(screen.getByTestId('where').textContent).toBe('/lounge')
})

test('the header menu in a room names the host for a member, and a member who cannot play without "is"', () => {
  const lounge = makeLounge({
    room: makeRoom({ phase: 'paused' }), memberId: 'u3:d3',
    members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Jo', cant_play: 'no_codec' }), makeMember({ id: 'u3:d3', user_id: 'u3', name: 'Kim' })],
  })
  mount(lounge)
  expect(screen.getByText(/ is the host$/)).toBeTruthy()
  expect(screen.getByText("Jo can't play")).toBeTruthy()
})

test('the header menu in a room with no title yet says how to start one', () => {
  const lounge = makeLounge({ room: makeRoom({ item_id: null }), memberId: 'u1:d1', members: [makeMember()] })
  mount(lounge)
  expect(screen.getByText('No title yet')).toBeTruthy()
  expect(screen.getByText('Play any title to watch it in the room.')).toBeTruthy()
})

test("the header menu in a room: the title's poster opens it in the player page", () => {
  const play = vi.fn()
  const lounge = makeLounge({ room: makeRoom({ phase: 'paused' }), memberId: 'u1:d1', members: [makeMember()] })
  mount(lounge, [], play)
  fireEvent.click(screen.getByRole('button', { name: /^Play / }))
  expect(play).toHaveBeenCalledWith(expect.objectContaining({ id: String(makeRoom().item_id), page: true }))
  expect(screen.queryByRole('button', { name: /^Play / })).toBeNull() // the menu closed
})
