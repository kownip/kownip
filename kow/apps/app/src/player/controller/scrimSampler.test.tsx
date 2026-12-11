import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { useEffect, useRef, useState } from 'react'
import { GRID } from '../scrim'
import { PlayerController } from './PlayerController'

/** The video that the hook sees: a picture of one grey level, and the frame callbacks that wait for a frame. */
interface Fake { paused: boolean; currentTime: number; readyState: number; videoWidth: number; videoHeight: number; grey: number; frames: Map<number, () => void>; asked: number }
let v: Fake
let hidden: boolean
let observers: Set<FakeResizeObserver>
let reads: ReturnType<typeof vi.fn>
let rects: ReturnType<typeof vi.fn>
/** Where the elements are, by their `data-at` ("left,top,width,height"). */
const place = (el: Element) => { const [x, y, w, h] = el.getAttribute('data-at')!.split(',').map(Number) as [number, number, number, number]; return new DOMRect(x, y, w, h) }

/** Reports each element once after it is observed, when `layout` runs. */
class FakeResizeObserver {
  fresh = new Set<Element>()
  seen = new Set<Element>()
  constructor(private cb: () => void) { observers.add(this) }
  observe(el: Element) { this.fresh.add(el); this.seen.add(el) }
  unobserve(el: Element) { this.fresh.delete(el); this.seen.delete(el) }
  disconnect() { this.fresh.clear(); this.seen.clear() }
  run() { if (this.fresh.size) { this.fresh.clear(); this.cb() } }
}

const withFrames = () => Object.assign(HTMLVideoElement.prototype, {
  requestVideoFrameCallback: (cb: () => void) => { v.frames.set(++v.asked, cb); return v.asked },
  cancelVideoFrameCallback: (id: number) => { v.frames.delete(id) },
})

beforeEach(() => {
  vi.useFakeTimers()
  v = { paused: true, currentTime: 0, readyState: 4, videoWidth: 1920, videoHeight: 1080, grey: 255, frames: new Map(), asked: 0 }
  hidden = false
  observers = new Set()
  vi.stubGlobal('ResizeObserver', FakeResizeObserver)
  vi.spyOn(document, 'hidden', 'get').mockImplementation(() => hidden)
  for (const k of ['paused', 'currentTime', 'readyState', 'videoWidth', 'videoHeight'] as const) vi.spyOn(HTMLVideoElement.prototype, k, 'get').mockImplementation(() => v[k])
  reads = vi.fn(() => ({ data: new Uint8ClampedArray(GRID.w * GRID.h * 4).fill(v.grey) }))
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({ drawImage: () => {}, getImageData: reads } as unknown as null)
  rects = vi.fn(function (this: Element) { return place(this) })
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(rects as () => DOMRect)
  withFrames()
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  for (const k of ['requestVideoFrameCallback', 'cancelVideoFrameCallback']) Reflect.deleteProperty(HTMLVideoElement.prototype, k)
})

/** The player as PlayerHost drives the controller: `on` while the controls show. */
function Player({ on = true, buttons = ['a'], state, at = '600,300,40,40' }: { on?: boolean; buttons?: string[]; state?: string; at?: string }) {
  const video = useRef<HTMLVideoElement>(null)
  const root = useRef<HTMLDivElement>(null)
  const [controller] = useState(() => new PlayerController({ startMs: 0, fetch: () => new Promise(() => {}), kindOf: async () => undefined, save: () => {}, notify: () => {} }))
  useEffect(() => {
    controller.start(video.current!)
    return () => controller.dispose()
  }, [controller])
  useEffect(() => { controller.scrim(on ? root.current : null) }, [controller, on])
  return (
    <div ref={root} data-at="0,0,1280,720" data-state={state}>
      <video ref={video} data-at="0,0,1280,720" muted />
      {buttons.map((id) => <button key={id} id={id} className="pl-btn" data-at={at}><i /></button>)}
    </div>
  )
}
const el = (id: string) => document.getElementById(id)!
const scrim = (id = 'a') => el(id).style.getPropertyValue('--pl-scrim')
const layout = () => act(async () => { await Promise.resolve(); observers.forEach((o) => o.run()) })
const fire = (type: string) => act(() => { document.querySelector('video')!.dispatchEvent(new Event(type)) })
const frame = () => act(() => { const due = [...v.frames.values()]; v.frames.clear(); due.forEach((cb) => cb()) })
const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms))
const see = (visible: boolean) => act(() => { hidden = !visible; document.dispatchEvent(new Event('visibilitychange')) })
/** Plays for `ms`, a frame every 40 ms. */
const play = async (ms: number) => { for (let t = 0; t < ms; t += 40) { await wait(40); v.currentTime += 0.04; frame() } }
const mount = async (props: Parameters<typeof Player>[0] = {}) => { const view = render(<Player {...props} />); await layout(); return view }

it('playing: one read per 250 ms at most, and none without a new frame', async () => {
  v.paused = false
  await mount()
  expect(reads).toHaveBeenCalledTimes(1)
  await play(200)
  expect(reads).toHaveBeenCalledTimes(1)
  await play(2000)
  expect(reads.mock.calls.length).toBeGreaterThanOrEqual(8)
  expect(reads.mock.calls.length).toBeLessThanOrEqual(9)
  await wait(250)
  const before = reads.mock.calls.length
  await wait(5000) // the picture stalls: no new frame
  expect(reads).toHaveBeenCalledTimes(before)
})

it('playing: a seek and a play event do not read more often', async () => {
  v.paused = false
  await mount()
  for (let i = 0; i < 5; i++) { fire('seeked'); fire('play'); await wait(10); frame() }
  expect(reads).toHaveBeenCalledTimes(1)
  await play(280)
  expect(reads).toHaveBeenCalledTimes(2)
})

it('paused: reads once when the controls show and once after a pause, a seek and a load, then nothing', async () => {
  await mount()
  expect(reads).toHaveBeenCalledTimes(1)
  expect(Number(scrim())).toBeGreaterThan(0.4)
  let n = 1
  for (const [type, shown] of [['pause', false], ['seeked', false], ['loadeddata', false], ['seeked', true]] as const) {
    if (shown) frame() // the callback for the new picture, before its event
    fire(type)
    await wait(250)
    expect(reads).toHaveBeenCalledTimes(++n)
    await wait(5000)
    expect(reads).toHaveBeenCalledTimes(n)
  }
  expect(vi.getTimerCount()).toBe(0)
})

it('paused: the read comes after the new frame, which Safari can show after `seeked`', async () => {
  await mount()
  await wait(1000)
  fire('seeked')
  await wait(100)
  v.grey = 0
  await wait(150)
  expect(scrim()).toBe('0.1')
  expect(reads).toHaveBeenCalledTimes(2)
})

it('a seek drops the frame request (Safari): the event makes a new one', async () => {
  v.paused = false
  await mount()
  expect(v.frames.size).toBe(1)
  v.frames.clear()
  fire('seeked')
  await play(2000)
  expect(reads.mock.calls.length).toBeGreaterThanOrEqual(8)
})

it('a lost frame request (Safari): the picture is read again while the video moves on', async () => {
  v.paused = false
  await mount()
  v.frames.clear()
  v.currentTime = 1
  await wait(1000)
  expect(reads).toHaveBeenCalledTimes(2)
  for (let t = 0; t < 4; t++) { v.currentTime += 0.25; await wait(250) } // no frame callback comes any more
  expect(reads).toHaveBeenCalledTimes(6)
})

it('a pause while a read waits for its time: one read', async () => {
  v.paused = false
  await mount()
  frame()
  v.paused = true
  v.grey = 0
  fire('pause')
  await wait(2000)
  expect(scrim()).toBe('0.1')
  expect(reads).toHaveBeenCalledTimes(2)
})

it('a picture that is not there yet is read when it can play', async () => {
  v.readyState = 1
  await mount()
  fire('seeked')
  await wait(1000)
  expect(reads).not.toHaveBeenCalled()
  v.readyState = 4
  fire('canplay')
  await wait(1000)
  expect(reads).toHaveBeenCalledTimes(1)
  fire('canplay')
  await wait(1000)
  expect(reads).toHaveBeenCalledTimes(1)
})

it('a hidden tab reads nothing, and reads once when it shows again', async () => {
  v.paused = false
  await mount()
  expect(v.frames.size).toBe(1)
  see(false)
  expect(v.frames.size).toBe(0)
  await play(2000)
  fire('play'); fire('seeked'); fire('loadeddata')
  await play(2000)
  v.paused = true
  fire('pause')
  await wait(2000)
  expect(reads).toHaveBeenCalledTimes(1)
  see(true)
  expect(reads).toHaveBeenCalledTimes(2)
  await wait(5000)
  expect(reads).toHaveBeenCalledTimes(2)
})

it('without requestVideoFrameCallback it reads every 250 ms, only while the video moves on', async () => {
  for (const k of ['requestVideoFrameCallback', 'cancelVideoFrameCallback']) Reflect.deleteProperty(HTMLVideoElement.prototype, k)
  await mount()
  await wait(2000)
  expect(reads).toHaveBeenCalledTimes(1)
  v.paused = false
  fire('play')
  await wait(0)
  expect(reads).toHaveBeenCalledTimes(2)
  await play(1000)
  expect(reads).toHaveBeenCalledTimes(6)
  await wait(250)
  const before = reads.mock.calls.length
  await wait(2000) // stalled
  expect(reads).toHaveBeenCalledTimes(before)
  v.paused = true
  fire('pause')
  await wait(2000)
  expect(reads).toHaveBeenCalledTimes(before + 1)
  expect(vi.getTimerCount()).toBe(0)
})

it('a picture above 1920×1080 is not read and its buttons keep the CSS default, also when the size changes', async () => {
  v.paused = false
  await mount()
  expect(scrim()).not.toBe('')
  v.videoWidth = 2560; v.videoHeight = 1440
  fire('resize')
  await play(400)
  expect(scrim()).toBe('')
  await play(1000)
  expect(reads).toHaveBeenCalledTimes(1)
  v.paused = true
  await wait(1000)
  v.videoWidth = 1920; v.videoHeight = 1080
  fire('resize')
  await wait(250)
  expect(scrim()).not.toBe('')
})

it('a picture that the page may not read leaves the CSS default', async () => {
  reads.mockImplementation(() => { throw new DOMException('', 'SecurityError') })
  await mount()
  fire('seeked')
  await wait(250)
  expect(reads).toHaveBeenCalledTimes(2)
  expect(scrim()).toBe('')
})

it('a new button gets its value after the next layout, with no new read of the picture', async () => {
  const view = await mount()
  view.rerender(<Player buttons={['a', 'b']} />)
  expect(scrim('b')).toBe('')
  await layout()
  expect(scrim('b')).toBe(scrim('a'))
  expect(reads).toHaveBeenCalledTimes(1)
})

it('the places are read when something can have moved a button, not with each picture', async () => {
  v.paused = false
  const view = await mount()
  const all = 2 // the video and one button
  expect(rects).toHaveBeenCalledTimes(all)
  await play(2000)
  await layout()
  expect(rects).toHaveBeenCalledTimes(all)
  const ended = (target: Element, type: string, propertyName?: string) => act(() => { target.dispatchEvent(Object.assign(new Event(type, { bubbles: true }), propertyName && { propertyName })) })
  // Not a move: the scrim's own transition, and an icon inside its button.
  ended(el('a'), 'transitionend', '--pl-scrim')
  ended(el('a').querySelector('i')!, 'transitionend', 'transform')
  ended(el('a').querySelector('i')!, 'animationend')
  await layout()
  expect(rects).toHaveBeenCalledTimes(all)
  let n = 1
  for (const move of [
    () => ended(el('a'), 'transitionend', 'transform'),
    () => ended(el('a'), 'transitioncancel', 'scale'),
    () => ended(el('a').parentElement!, 'animationend'),
    () => ended(document.querySelector('video')!, 'transitionend', 'width'), // the volume slider pushes its neighbours
    () => view.rerender(<Player state="up" />), // reduced motion: no transition tells
    () => act(() => { el('a').parentElement!.style.setProperty('--pl-ui', '0.5') }),
  ]) {
    move()
    await layout()
    expect(rects).toHaveBeenCalledTimes(all * ++n)
  }
})

it('a button that moved off the picture takes the floor, with no new read of the picture', async () => {
  v.videoHeight = 800 // black bars above and below
  const view = await mount()
  expect(Number(scrim())).toBeGreaterThan(0.4)
  view.rerender(<Player at="600,10,40,40" state="moved" />)
  await layout()
  expect(scrim()).toBe('0.1')
  expect(reads).toHaveBeenCalledTimes(1)
})

it('a change up to 0.01 is not written, and small steps do not drift from the picture', async () => {
  v.grey = 200
  await mount()
  const set = vi.spyOn(el('a').style, 'setProperty')
  const first = scrim()
  v.grey = 201
  fire('seeked')
  await wait(250)
  expect(set).not.toHaveBeenCalled()
  expect(scrim()).toBe(first)
  const { luminance, scrimFor } = await import('../scrim')
  for (let grey = 202; grey <= 255; grey++) {
    v.grey = grey
    fire('seeked')
    await wait(250)
    expect(Math.abs(Number(scrim()) - scrimFor(luminance(grey, grey, grey)))).toBeLessThanOrEqual(0.01)
  }
  expect(set.mock.calls.length).toBeGreaterThan(5)
  expect(set.mock.calls.length).toBeLessThan(40)
})

it('controls that hide, and a player that closes, leave no frame request, timer or listener', async () => {
  v.paused = false
  const view = await mount()
  expect(v.frames.size).toBe(1)
  view.rerender(<Player on={false} />)
  expect(v.frames.size).toBe(0)
  fire('seeked')
  view.rerender(<Player />)
  await layout()
  expect(reads).toHaveBeenCalledTimes(2)
  expect(v.frames.size).toBe(1)
  const video = document.querySelector('video')!
  view.unmount()
  expect(v.frames.size).toBe(0)
  video.dispatchEvent(new Event('loadeddata'))
  await wait(2000)
  expect(vi.getTimerCount()).toBe(0)
  expect(reads).toHaveBeenCalledTimes(2)
})
