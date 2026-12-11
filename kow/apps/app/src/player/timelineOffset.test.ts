import { describe, expect, it } from 'vitest'
import { elementMs, registerTimelineOffset, roomMs, timelineOffsetMs, trackHlsOffset } from './timelineOffset'

const EVENTS = { LEVEL_LOADED: 'level', FRAG_PARSED: 'parsed' }

type Listener = Parameters<Parameters<typeof trackHlsOffset>[0]['on']>[1]

class FakeHls {
  private handlers = new Map<string, Listener[]>()
  on(event: string, cb: Listener) {
    this.handlers.set(event, [...(this.handlers.get(event) ?? []), cb])
  }
  emit(event: string, data: Parameters<Listener>[1]) {
    for (const cb of this.handlers.get(event) ?? []) cb(event, data)
  }
}

const fragments = (starts: number[]) => starts.map((start, i) => ({ level: 0, sn: i + 1, start }))
const parsed = (sn: number, video: number | undefined, extra: object = {}) => ({
  frag: { level: 0, sn, type: 'main', start: video ?? 0, elementaryStreams: { video: video === undefined ? null : { startPTS: video } }, ...extra },
})

describe('timeline offset', () => {
  it('converts both ways', () => {
    expect(roomMs(10_080, -80)).toBe(10_000)
    expect(elementMs(10_000, -80)).toBe(10_080)
    expect(elementMs(roomMs(5_000, -21.3), -21.3)).toBeCloseTo(5_000)
  })

  it('is 0 for an element nothing registered an offset for', () => {
    const el = {}
    expect(timelineOffsetMs(el)).toBe(0)
    expect(timelineOffsetMs(null)).toBe(0)
    registerTimelineOffset(el, () => -80)
    expect(timelineOffsetMs(el)).toBe(-80)
    registerTimelineOffset(el, null)
    expect(timelineOffsetMs(el)).toBe(0)
  })

  it('is 0 before hls.js has parsed a fragment', () => {
    const hls = new FakeHls()
    const offset = trackHlsOffset(hls, EVENTS)
    hls.emit('level', { details: { fragments: fragments([0, 4]) } })
    expect(offset()).toBe(0)
  })

  it('is the playlist start of the fragment minus where hls.js put its first video frame', () => {
    const hls = new FakeHls()
    const offset = trackHlsOffset(hls, EVENTS)
    hls.emit('level', { details: { fragments: fragments([0, 4, 8]) } })
    // B-frame remux: the first video PTS is 80 ms after the DTS hls.js counts from.
    hls.emit('parsed', parsed(1, 0.08))
    expect(offset()).toBeCloseTo(-80)
    // A transcode: the AAC priming frame is 1024/48000 s before the video.
    hls.emit('parsed', parsed(2, 4 + 1024 / 48000))
    expect(offset()).toBeCloseTo(-21.333, 2)
  })

  it('uses the playlist start from load time, not the start hls.js has moved since', () => {
    const hls = new FakeHls()
    const offset = trackHlsOffset(hls, EVENTS)
    const frags = fragments([0, 4])
    hls.emit('level', { details: { fragments: frags } })
    frags[1]!.start = 4.0213 // hls.js re-anchors the fragment to the media
    hls.emit('level', { details: { fragments: frags } })
    hls.emit('parsed', parsed(2, 4.0213))
    expect(offset()).toBeCloseTo(-21.3)
  })

  it('works from a fragment hls.js started in the middle', () => {
    const hls = new FakeHls()
    const offset = trackHlsOffset(hls, EVENTS)
    hls.emit('level', { details: { fragments: fragments([0, 4, 8, 12]) } })
    hls.emit('parsed', parsed(4, 12.008))
    expect(offset()).toBeCloseTo(-8)
  })

  it('leaves it alone for audio-only fragments, other playlists and unknown fragments', () => {
    const hls = new FakeHls()
    const offset = trackHlsOffset(hls, EVENTS)
    hls.emit('level', { details: { fragments: fragments([0, 4]) } })
    hls.emit('parsed', parsed(1, 0.08))
    hls.emit('parsed', parsed(2, undefined))
    hls.emit('parsed', parsed(2, 4.5, { type: 'audio' }))
    hls.emit('parsed', parsed(9, 40.5))
    expect(offset()).toBeCloseTo(-80)
  })
})
