import { defineKeys, defineTextKey, readStored } from '@kow/shared'
import { APP_KEYS } from '../storageKeys'

export interface Probe {
  el: HTMLVideoElement
  time: number // element time to return to
  muted: boolean
  volume: number
  startedAt: number
  timeout: ReturnType<typeof setTimeout>
  settle: ReturnType<typeof setTimeout> | null
  frame: number | null
  mutedRetry: boolean
  loading: boolean // the element had not loaded by itself: a refusal means it cannot be started
}

export const hidden = (): boolean => typeof document !== 'undefined' && document.visibilityState === 'hidden'

export type StreamKind = 'remux' | 'transcode'

// A running average over the last few samples, seeded with one value.
export class Average {
  private values: number[]
  private seeded = true
  constructor(seed: number, private readonly keep = 5, private readonly replaceSeed = false) {
    this.values = [seed]
  }
  add(v: number): void {
    if (this.replaceSeed && this.seeded) this.values = []
    this.seeded = false
    this.values.push(v)
    if (this.values.length > this.keep) this.values.shift()
  }
  get value(): number {
    return this.values.reduce((a, b) => a + b, 0) / this.values.length
  }
}

export const EVENTS = [
  'play', 'pause', 'seeking', 'seeked', 'canplay', 'playing', 'waiting',
  'loadeddata', 'loadstart', 'emptied', 'error', 'progress',
  'webkitendfullscreen', // Safari's own full-screen player (iPhone) closed
] as const

/** True while the element is in Safari's own full-screen player (iPhone: `webkitEnterFullscreen`), where the person has
    only Apple's controls. */
export const nativeFullscreen = (el: HTMLVideoElement): boolean =>
  (el as HTMLVideoElement & { webkitDisplayingFullscreen?: boolean }).webkitDisplayingFullscreen === true

// Some players (TV browsers) keep their own playback rate. Tried once per element, before the rate is needed.
export function takesRate(el: HTMLVideoElement): boolean {
  try {
    el.playbackRate = 1.01
    const ok = Math.abs(el.playbackRate - 1.01) < 0.001
    el.playbackRate = 1
    return ok
  } catch {
    return false
  }
}

// The seek estimate is learned per device and kept: the first landing of the next room uses it, not the seed.
export const seekKey = defineKeys((kind) => defineTextKey(APP_KEYS.watchPartySeekPrefix + kind, 0, (v) => { const n = Number(v); return Number.isFinite(n) && n > 0 ? n : undefined }, (ms) => String(Math.round(ms))))
export function seekAverage(kind: StreamKind, seed: number): Average {
  return new Average(readStored(seekKey(kind)) || seed, 5, true)
}

export interface FrameMeta {
  mediaTime: number
  expectedDisplayTime?: number
}

export type VideoFrameElement = HTMLVideoElement & {
  requestVideoFrameCallback?: (cb: (now: number, meta: FrameMeta) => void) => number
  cancelVideoFrameCallback?: (id: number) => void
}
