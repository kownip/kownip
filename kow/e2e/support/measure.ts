// Reading the player and measuring sync. Positions are on the stream timeline (timelineOffsetMs, imported from the
// Vite dev server), so a host and a guest that play different streams still compare.
import type { Page } from '@playwright/test'

export interface Reading {
  /** Stream-timeline position, ms. */
  pos: number
  paused: boolean
  readyState: number
  duration: number
  /** Wall clock of the reading, ms (performance.timeOrigin + now). Both pages share the machine's clock. */
  t: number
}

const READ = `(async () => {
  const v = document.querySelector('video')
  if (!v) return null
  let off = 0
  try { off = (await import('/src/player/timelineOffset.ts')).timelineOffsetMs(v) } catch {}
  return { pos: v.currentTime * 1000 + off, paused: v.paused, readyState: v.readyState, duration: v.duration, t: performance.timeOrigin + performance.now() }
})()`

export async function readPosition(page: Page): Promise<Reading | null> {
  return page.evaluate(READ) as Promise<Reading | null>
}

export async function readPair(a: Page, b: Page): Promise<[Reading | null, Reading | null]> {
  return Promise.all([readPosition(a), readPosition(b)])
}

/** |a - b| in ms, with both readings moved to the later reading's wall-clock time (a playing video moves on). */
export function diffMs(a: Reading | null, b: Reading | null): number | null {
  if (!a || !b) return null
  const t = Math.max(a.t, b.t)
  const at = a.pos + (a.paused ? 0 : t - a.t)
  const bt = b.pos + (b.paused ? 0 : t - b.t)
  return Math.abs(at - bt)
}

export interface Sample { at: number; diff: number | null; a: number | null; b: number | null; aPaused: boolean | null; bPaused: boolean | null }

/** Reads both players every `everyMs` for `seconds`. Only the first sample is taken at once. */
export async function sampleSync(a: Page, b: Page, seconds = 20, everyMs = 500): Promise<Sample[]> {
  const out: Sample[] = []
  const t0 = Date.now()
  while (Date.now() - t0 <= seconds * 1000) {
    const [ra, rb] = await readPair(a, b)
    out.push({ at: (Date.now() - t0) / 1000, diff: diffMs(ra, rb), a: ra && Math.round(ra.pos), b: rb && Math.round(rb.pos), aPaused: ra?.paused ?? null, bPaused: rb?.paused ?? null })
    await a.waitForTimeout(everyMs)
  }
  return out
}

export function median(values: number[]): number {
  const s = [...values].sort((x, y) => x - y)
  const m = s.length >> 1
  return s.length % 2 ? s[m]! : (s[m - 1]! + s[m]!) / 2
}

export const diffs = (samples: Sample[]): number[] => samples.flatMap((s) => (s.diff === null ? [] : [s.diff]))

/** Records the video's play, pause and playing events in `window.__ev` as [Date.now(), type]. Install before the page loads. */
export const RECORD_EVENTS = `(() => {
  window.__ev = []
  for (const t of ['play', 'pause', 'playing', 'seeking']) {
    document.addEventListener(t, (e) => { if (e.target && e.target.tagName === 'VIDEO') window.__ev.push([Date.now(), t]) }, true)
  }
})()`

/** A re-land is a pause, more than 300 ms after the click, that is followed by playing again. */
export async function relands(page: Page, clickedAt: number): Promise<number[]> {
  const ev = await page.evaluate<Array<[number, string]>>('window.__ev')
  const after = ev.filter((e) => e[0] >= clickedAt)
  const playing = after.find((e) => e[1] === 'playing')?.[0]
  if (playing === undefined) return []
  return after
    .filter((e) => e[1] === 'pause' && e[0] > playing && e[0] - clickedAt > 300 && after.some((f) => f[1] === 'playing' && f[0] > e[0]))
    .map((e) => e[0] - clickedAt)
}

/** Time from the click until the first `playing` event after it, ms. */
export async function firstPlaying(page: Page, clickedAt: number): Promise<number | null> {
  const ev = await page.evaluate<Array<[number, string]>>('window.__ev')
  const e = ev.find((x) => x[0] >= clickedAt && x[1] === 'playing')
  return e ? e[0] - clickedAt : null
}

/** What a browser reports when its tab is in the background: the document is hidden and nothing paints.
    Playwright pages always report visible, so the hidden state is emulated. */
export const HIDDEN_TAB = `(() => {
  Object.defineProperty(Document.prototype, 'visibilityState', { get: () => 'hidden', configurable: true })
  Object.defineProperty(Document.prototype, 'hidden', { get: () => true, configurable: true })
  window.requestAnimationFrame = () => 0
  window.cancelAnimationFrame = () => {}
  HTMLVideoElement.prototype.requestVideoFrameCallback = function () { return 0 }
  HTMLVideoElement.prototype.cancelVideoFrameCallback = function () {}
})()`

/** Firefox only. With an audio output that is asleep (a USB interface that is off) an unmuted video never advances, and
    no Firefox pref avoids the device. The elements are always muted, so the clock runs. */
export const MUTE_MEDIA = `(() => {
  const muted = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, 'muted')
  Object.defineProperty(HTMLMediaElement.prototype, 'muted', { ...muted, set(value) { muted.set.call(this, true) } })
  const create = document.createElement.bind(document)
  document.createElement = (tag, options) => { const el = create(tag, options); if (el instanceof HTMLMediaElement) muted.set.call(el, true); return el }
  new MutationObserver((records) => {
    for (const r of records) for (const n of r.addedNodes) if (n instanceof HTMLMediaElement) muted.set.call(n, true)
  }).observe(document, { childList: true, subtree: true })
  const play = HTMLMediaElement.prototype.play
  HTMLMediaElement.prototype.play = function () { muted.set.call(this, true); return play.call(this) }
})()`
