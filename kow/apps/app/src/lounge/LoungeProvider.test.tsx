import { afterEach, expect, test, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import type { PlaybackEngine } from '../player/engine'
import { LoungeProvider } from './LoungeProvider'

const engine = vi.hoisted(() => ({ value: 'hlsjs' as PlaybackEngine }))
const hellos = vi.hoisted(() => [] as unknown[])
vi.mock('../player/engine', () => ({ playbackEngine: () => engine.value }))
vi.mock('./socket', () => ({
  LoungeSocket: class {
    constructor(opts: { hello: () => unknown }) { hellos.push(opts.hello()) }
    send() { return true }
    refreshClock() {}
    close() {}
    connect() {}
  },
}))

afterEach(() => { cleanup(); hellos.length = 0 })

test.each([
  ['hlsjs', 'hls.js'],
  ['native', 'native'],
] as const)('the hello frame names the %s engine', (value, wire) => {
  engine.value = value
  render(<LoungeProvider url="ws://x/room" deviceId="dev"><div /></LoungeProvider>)
  expect(hellos).toEqual([{ t: 'hello', device_id: 'dev', caps: { rate: false }, engine: wire }])
})
