import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { StrictMode, useContext, type ReactNode } from 'react'
import { PlayerProvider } from './PlayerHost'
import { attachPlayback } from './engine'
import { SyncContext, type RoomSync } from './transport'
import { LoungeContext, useLounge } from '../lounge/useLounge'
import { expectWire, makeLounge, makeMember, makeRoom, settings } from '../lounge/testing'
import type { Lounge } from '../lounge/useLounge'
import { LoungeProvider } from '../lounge/LoungeProvider'
import { SessionContext, type LoungeSession } from '../lounge/session'
import { requestPlayback, saveProgress } from '../title/playback'

vi.mock('./engine', async (importOriginal) => ({ ...(await importOriginal<typeof import('./engine')>()), attachPlayback: vi.fn(() => () => {}) }))
vi.mock('../queries/titleCalls', () => ({ loadFiles: vi.fn(async () => ({ files: [] })) }))
vi.mock('../title/playback', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../title/playback')>()),
  requestPlayback: vi.fn(async () => ({ url: '/stream/a.m3u8', mode: 'remux', segments: [], tracks: { audio: 1 } })),
  loadSubtitle: vi.fn(async () => null),
  loadItemAudio: vi.fn(async () => null),
  saveProgress: vi.fn(async () => ({})),
}))
const sockets: { connect: ReturnType<typeof vi.fn>; close: ReturnType<typeof vi.fn> }[] = []
vi.mock('../lounge/socket', () => ({
  LoungeSocket: class {
    connect = vi.fn()
    close = vi.fn()
    send = vi.fn(() => true)
    resetClock = vi.fn()
    constructor() { sockets.push(this) }
  },
}))

interface Fake { paused: boolean; currentTime: number; duration: number; readyState: number; volume: number; muted: boolean }
const state = new WeakMap<HTMLMediaElement, Fake>()
const fake = (el: HTMLMediaElement) => {
  let s = state.get(el)
  if (!s) { s = { paused: true, currentTime: 0, duration: NaN, readyState: 0, volume: 1, muted: false }; state.set(el, s) }
  return s
}
const saved: Record<string, PropertyDescriptor | undefined> = {}
const proto = HTMLMediaElement.prototype
const patch = (name: string, desc: PropertyDescriptor) => { saved[name] = Object.getOwnPropertyDescriptor(proto, name); Object.defineProperty(proto, name, { configurable: true, ...desc }) }
function installMedia() {
  for (const k of ['paused', 'readyState']) patch(k, { get(this: HTMLMediaElement) { return fake(this)[k as 'paused' | 'readyState'] } })
  patch('textTracks', { get() { return Object.assign(new EventTarget(), { length: 0 }) } })
  patch('buffered', { get() { return { length: 0, start: () => 0, end: () => 0 } } })
  for (const k of ['currentTime', 'duration', 'volume', 'muted'] as const) {
    patch(k, { get(this: HTMLMediaElement) { return fake(this)[k] }, set(this: HTMLMediaElement, v: never) { if (k !== 'duration') (fake(this)[k] as unknown) = v } })
  }
  patch('play', { value: vi.fn(function (this: HTMLMediaElement) { fake(this).paused = false; return Promise.resolve() }), writable: true })
  patch('pause', { value: vi.fn(function (this: HTMLMediaElement) { fake(this).paused = true; this.dispatchEvent(new Event('pause')) }), writable: true })
}
const advance = async (ms: number) => { for (let i = 0; i < Math.max(ms, 1); i++) await act(() => vi.advanceTimersByTimeAsync(1)) }

const lounge = makeLounge

async function open(wrap: (c: ReactNode) => ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      <MemoryRouter initialEntries={['/watch/m1?title=Movie']}>{wrap(<PlayerProvider><div /></PlayerProvider>)}</MemoryRouter>
    </QueryClientProvider>,
  )
  await advance(0)
}

beforeEach(() => {
  vi.useFakeTimers()
  installMedia()
  vi.stubGlobal('matchMedia', (query: string) => ({ matches: true, media: query, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, onchange: null, dispatchEvent: () => false }))
  document.documentElement.setAttribute('data-reduced-motion', '') // the opening ends at once
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  vi.mocked(requestPlayback).mockClear()
  vi.mocked(saveProgress).mockClear()
  vi.mocked(attachPlayback).mockClear()
  sockets.length = 0
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  for (const [k, d] of Object.entries(saved)) { if (d) Object.defineProperty(proto, k, d); else delete (proto as unknown as Record<string, unknown>)[k] }
})

const pauseOnce = async () => {
  const v = document.querySelector('video')!
  fake(v).duration = 600
  v.currentTime = 30
  await act(async () => { v.dispatchEvent(new Event('pause')) })
}

describe('PlayerHost in a lounge', () => {
  it('saves progress as before without a lounge', async () => {
    await open((c) => c)
    await pauseOnce()
    expect(saveProgress).toHaveBeenCalled()
  })

  it('saves progress for a member with their own access', async () => {
    await open((c) => <LoungeContext.Provider value={lounge()}>{c}</LoungeContext.Provider>)
    await pauseOnce()
    expect(saveProgress).toHaveBeenCalled()
  })

  it('saves no progress for a pass-only member', async () => {
    await open((c) => <LoungeContext.Provider value={lounge({ passOnly: true })}>{c}</LoungeContext.Provider>)
    await pauseOnce()
    expect(saveProgress).not.toHaveBeenCalled()
  })

  it('reports a /playback failure to the room', async () => {
    const reportFailure = vi.fn()
    vi.mocked(requestPlayback).mockRejectedValueOnce(new Error('down'))
    await open((c) => <LoungeContext.Provider value={lounge({ reportFailure })}>{c}</LoungeContext.Provider>)
    expect(reportFailure).toHaveBeenCalledWith("The server didn't start the stream. Check that it is reachable.")
  })
})

describe('transport choice', () => {
  const room = (item_id: string) => lounge({ room: makeRoom({ item_id }), memberId: 'u1:d1', members: [makeMember()] })
  const spy = () => {
    const attach = vi.fn<RoomSync['attach']>()
    const factory: RoomSync = { attach, userPlay: () => Promise.resolve(), userPause: () => {}, userSeek: () => {}, userSkip: () => 0 }
    return { attach, factory }
  }

  it("drives the player of the room's own title with the room", async () => {
    const { attach, factory } = spy()
    await open((c) => <SyncContext.Provider value={factory}><LoungeContext.Provider value={room('m1')}>{c}</LoungeContext.Provider></SyncContext.Provider>)
    expect(attach.mock.calls.at(-1)![0]()).toBe(document.querySelector('video'))
  })

  it('strict mode gives the room the element once and makes one engine', async () => {
    const { attach, factory } = spy()
    await open((c) => <StrictMode><SyncContext.Provider value={factory}><LoungeContext.Provider value={room('m1')}>{c}</LoungeContext.Provider></SyncContext.Provider></StrictMode>)
    await advance(20)
    const held = attach.mock.calls.filter(([get]) => get() !== null).length - attach.mock.calls.filter(([get]) => get() === null).length
    expect(held).toBe(1)
    expect(attach.mock.calls.at(-1)![0]()).toBe(document.querySelector('video'))
    expect(vi.mocked(attachPlayback)).toHaveBeenCalledTimes(1)
  })

  it('plays any other title on its own: the room never gets the element, and keeps no say over its controls', async () => {
    const { attach, factory } = spy()
    const l = lounge({ room: makeRoom({ item_id: 'm9', settings: { ...settings, control: 'host' }, host: 'u2' }), memberId: 'u1:d1', members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })] })
    await open((c) => <SyncContext.Provider value={factory}><LoungeContext.Provider value={l}>{c}</LoungeContext.Provider></SyncContext.Provider>)
    expect(attach).not.toHaveBeenCalled()
    expect((screen.getByRole('button', { name: 'Play' }) as HTMLButtonElement).disabled).toBe(false)
  })

  it("a room the page entered by itself does not drive the player of its title until the person joins, and sends no here", async () => {
    const { attach, factory } = spy()
    const l = { ...room('m1'), send: vi.fn() }
    const s: LoungeSession = { entered: { id: 'r1', auto: true }, enter: vi.fn(), claim: vi.fn(), exit: vi.fn(), farewell: null, clearFarewell: vi.fn() }
    await open((c) => <SessionContext.Provider value={s}><SyncContext.Provider value={factory}><LoungeContext.Provider value={l}>{c}</LoungeContext.Provider></SyncContext.Provider></SessionContext.Provider>)
    expect(attach).not.toHaveBeenCalled()
    expect(l.send).not.toHaveBeenCalledWith({ t: 'here' })
  })

  it('plays any title on its own in a room with no title', async () => {
    const { attach, factory } = spy()
    const l = lounge({ room: makeRoom({ item_id: null, file_id: null, phase: 'idle' }), memberId: 'u1:d1', members: [makeMember()] })
    await open((c) => <SyncContext.Provider value={factory}><LoungeContext.Provider value={l}>{c}</LoungeContext.Provider></SyncContext.Provider>)
    expect(attach).not.toHaveBeenCalled()
  })
})

describe('host-only control', () => {
  const room = (control: 'host' | 'everyone', host: string) => lounge({
    room: makeRoom({ host, settings: { ...settings, control } }), memberId: 'u1:d1', members: [makeMember(), makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })],
  })

  it('turns off play, skip and seek for a guest', async () => {
    await open((c) => <LoungeContext.Provider value={room('host', 'u2')}>{c}</LoungeContext.Provider>)
    for (const name of ['Play', 'Back 10 seconds', 'Forward 10 seconds']) expect((screen.getByRole('button', { name }) as HTMLButtonElement).disabled).toBe(true)
    expect(screen.getByRole('slider', { name: 'Seek' }).getAttribute('aria-disabled')).toBe('true')
  })

  it('leaves them on for the host', async () => {
    await open((c) => <LoungeContext.Provider value={room('host', 'u1')}>{c}</LoungeContext.Provider>)
    expect((screen.getByRole('button', { name: 'Play' }) as HTMLButtonElement).disabled).toBe(false)
  })
})

describe('LoungeProvider', () => {
  const Probe = () => {
    const l = useLounge()
    const sync = useContext(SyncContext)
    return <p>{l ? `in room ${String(l.passOnly)} ${sync ? 'synced' : 'solo'}` : 'solo'}</p>
  }

  it('is null without a provider', () => {
    render(<Probe />)
    expect(screen.getByText('solo')).toBeInTheDocument()
  })

  it('connects one socket, serves the lounge transport, and closes on unmount', async () => {
    render(<LoungeProvider url="ws://x/ws" deviceId="d" passOnly><Probe /></LoungeProvider>)
    await advance(0)
    expect(sockets).toHaveLength(1)
    expect(sockets[0]!.connect).toHaveBeenCalled()
    expect(screen.getByText('in room true synced')).toBeInTheDocument()
    cleanup()
    expect(sockets[0]!.close).toHaveBeenCalled()
  })
})

describe('presence', () => {
  const sam = makeMember({ id: 'u2:d2', user_id: 'u2', name: 'Sam' })
  const at = (item: string | null, me = makeMember(), host = 'u1') => lounge({
    room: makeRoom({ item_id: item, file_id: item ? 'f1' : null, phase: item ? 'paused' : 'idle', host }), memberId: me.id, members: [me, sam], send,
  })
  let send = vi.fn()
  beforeEach(() => { send = vi.fn(expectWire) })
  const sent = () => send.mock.calls.map(([m]) => (m as { t: string }).t)

  async function mountAt(l: Lounge) {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
    const tree = (v: Lounge) => (
      <QueryClientProvider client={client}>
        <MemoryRouter initialEntries={['/', '/watch/m1?title=Movie']} initialIndex={1}>
          <LoungeContext.Provider value={v}><PlayerProvider><div /></PlayerProvider></LoungeContext.Provider>
        </MemoryRouter>
      </QueryClientProvider>
    )
    const view = render(tree(l))
    await advance(0)
    return async (v: Lounge) => { view.rerender(tree(v)); await advance(5) }
  }

  it("sends here when the player of the room's title attaches, and away when a member stops it", async () => {
    await mountAt(at('m1', makeMember(), 'u2'))
    expect(sent()).toEqual(['here'])
    await act(async () => { screen.getByRole('button', { name: 'Back' }).click() })
    await advance(5)
    expect(sent()).toEqual(['here', 'away'])
    expect(document.querySelector('video')).toBeNull()
  })

  it('the host stopping the room title sends clear_item instead of away', async () => {
    await mountAt(at('m1'))
    await act(async () => { screen.getByRole('button', { name: 'Back' }).click() })
    await advance(5)
    expect(sent()).toEqual(['here', 'clear_item'])
  })

  it('a title of their own sends away, and stopping it sends nothing more', async () => {
    await mountAt(at('m9'))
    expect(sent()).toEqual(['away'])
    await act(async () => { screen.getByRole('button', { name: 'Back' }).click() })
    await advance(5)
    expect(sent()).toEqual(['away'])
  })

  it("a room that goes idle closes the player of its title; the member's device then says away", async () => {
    const rerender = await mountAt(at('m1', makeMember(), 'u2'))
    expect(document.querySelector('video')).not.toBeNull()
    await rerender(at(null, makeMember(), 'u2'))
    expect(document.querySelector('video')).toBeNull()
    expect(sent()).toEqual(['here', 'away'])
  })

  it('a room that goes idle leaves the player of another title alone', async () => {
    const rerender = await mountAt(at('m9', makeMember(), 'u2'))
    await rerender(at(null, makeMember(), 'u2'))
    expect(document.querySelector('video')).not.toBeNull()
  })

  it('a title that was opened before the room went idle again is not closed by a later render', async () => {
    const rerender = await mountAt(at(null, makeMember(), 'u2'))
    await rerender(at(null, makeMember(), 'u2'))
    await rerender(lounge({ room: null }))
    await rerender(at(null, makeMember(), 'u2'))
    expect(document.querySelector('video')).not.toBeNull()
  })

  it('a room that moves to a new title sends no away from the old player', async () => {
    const rerender = await mountAt(at('m1', makeMember(), 'u2'))
    await rerender(at('m2', makeMember(), 'u2'))
    expect(sent()).toEqual(['here'])
  })

  it('sends here again after the socket reconnects', async () => {
    const rerender = await mountAt(at('m1', makeMember(), 'u2'))
    await rerender({ ...at('m1', makeMember(), 'u2'), connected: false })
    await rerender(at('m1', makeMember(), 'u2'))
    expect(sent()).toEqual(['here', 'here'])
  })
})
