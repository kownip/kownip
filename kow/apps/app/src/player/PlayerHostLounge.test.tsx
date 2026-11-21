import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { MemoryRouter } from 'react-router'
import { useContext, type ReactNode } from 'react'
import { PlayerProvider } from './PlayerHost'
import { TransportContext } from './transport'
import { LoungeContext, useLounge } from '../lounge/useLounge'
import { makeLounge, makeMember, makeRoom, settings } from '../lounge/testing'
import { LoungeProvider } from '../lounge/LoungeProvider'
import { requestPlayback, saveProgress } from '../title/playback'

vi.mock('./engine', async (importOriginal) => ({ ...(await importOriginal<typeof import('./engine')>()), attachPlayback: vi.fn(() => () => {}) }))
vi.mock('../title/api', () => ({ loadFiles: vi.fn(async () => []) }))
vi.mock('../title/playback', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../title/playback')>()),
  requestPlayback: vi.fn(async () => ({ url: '/stream/a.m3u8', mode: 'remux', tracks: { audio: 1 } })),
  loadSubtitle: vi.fn(async () => null as never),
  loadItemAudio: vi.fn(async () => null as never),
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
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(null)
  vi.mocked(requestPlayback).mockClear()
  vi.mocked(saveProgress).mockClear()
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
    const make = useContext(TransportContext)
    return <p>{l ? `in room ${String(l.passOnly)} ${make.name}` : 'solo'}</p>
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
    expect(screen.getByText(/in room true/)).toBeInTheDocument()
    cleanup()
    expect(sockets[0]!.close).toHaveBeenCalled()
  })
})
