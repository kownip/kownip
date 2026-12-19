/** The subtitle segment feed. moss serves a text subtitle track (ASS or WebVTT) in segments on the stream's time grid: an HLS
    media playlist gives each segment's length, and a segment holds the cues that start in it. The feed reads the playlist
    once, then fetches the segments near the playhead and hands each one's text to its consumer. */

import type { components } from '@kow/shared'

type StartSubtitle = NonNullable<components['schemas']['PlaybackResponse']['subtitle']>
/** Where a track's segments are, as the playback start answer gives them, with absolute URLs. */
export type SubtitleSegments = NonNullable<StartSubtitle['segments']>

/** One segment's place on the media clock, in seconds (the clock of `video.currentTime`). */
export interface SegmentRange {
  start: number
  end: number
  /** The segment's number, from its name in the playlist. The numbers can skip: a long key-frame interval takes several. */
  index: number
}

/** Segments fetched ahead of the one under the playhead. */
const AHEAD = 2
/** Requests in flight at one time. */
const MAX_IN_FLIGHT = 2
/** The waits before each new try of a request the server answered 503 (its read of that part of the file is still running). */
export const RETRY_MS = [1000, 2000]
/** The empty rule's span of fetched media, in seconds. */
const EMPTY_SPAN = 10 * 60

/** The server-relative paths of the start answer made absolute against `base` (the API base). */
export function absoluteSegments(s: SubtitleSegments, base: string): SubtitleSegments {
  return {
    ...s,
    playlist_url: base + s.playlist_url,
    segment_url: base + s.segment_url,
    ...(s.header_url !== undefined && { header_url: base + s.header_url }),
  }
}

/** The segments of an HLS media playlist: the length from each `#EXTINF`, the number from the name on the line after it
    (`seg-12-t1.vtt`). Throws on a name without a number. */
export function parsePlaylist(text: string): SegmentRange[] {
  const ranges: SegmentRange[] = []
  let at = 0
  let length: number | undefined
  for (const line of text.split(/\r\n|\r|\n/)) {
    const duration = /^#EXTINF:\s*([\d.]+)/.exec(line)
    if (duration) { length = Number(duration[1]); continue }
    if (length === undefined || !line || line.startsWith('#')) continue
    const index = /(?:^|\/)seg-(\d+)/.exec(line)
    if (!index || !Number.isFinite(length)) throw new Error(`subtitles: cannot read the playlist entry ${line}`)
    ranges.push({ start: at, end: at + length, index: Number(index[1]) })
    at += length
    length = undefined
  }
  return ranges
}

/** The position (0-based, in playlist order) of the segment under `t`. Before the first segment it is the first, after the
    last it is the last. -1 for an empty playlist. */
export function segmentAt(ranges: SegmentRange[], t: number): number {
  let lo = 0, hi = ranges.length
  while (lo < hi) { const mid = (lo + hi) >> 1; if (ranges[mid]!.start <= t) lo = mid + 1; else hi = mid }
  return ranges.length ? Math.max(0, lo - 1) : -1
}

/** The segments to have at playhead `t`, most urgent first: the one under `t` (its words show now), then `AHEAD` after it,
    then, nearest first, the earlier ones whose range meets [t - lookback, t) (a cue that started there can still show). */
export function wanted(ranges: SegmentRange[], t: number, lookback: number): number[] {
  const target = segmentAt(ranges, t)
  if (target < 0) return []
  const out = [target]
  for (let p = target + 1; p <= target + AHEAD && p < ranges.length; p++) out.push(p)
  for (let p = target - 1; p >= 0 && ranges[p]!.end > t - lookback; p--) out.push(p)
  return out
}

/** The parts of one track already fetched, so a layer that is rebuilt (full and mini player, the file's look falling back to
    the viewer's) does not fetch them again. Only the last track is kept. */
interface Cached {
  key: string
  ranges?: SegmentRange[]
  header?: string
  /** By position in the playlist. */
  texts: Map<number, string>
}
let cache: Cached | undefined

function cacheFor(key: string): Cached {
  if (cache?.key !== key) cache = { key, texts: new Map() }
  return cache
}

function pause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(resolve, ms)
    signal.addEventListener('abort', () => { clearTimeout(timer); reject(signal.reason) }, { once: true })
  })
}

/** The text at `url`. A 503 is tried again after each wait of `RETRY_MS`; any other error status, or a 503 after the last
    try, fails. */
async function fetchText(url: string, signal: AbortSignal): Promise<string> {
  for (let attempt = 0; ; attempt++) {
    const res = await fetch(url, { signal })
    if (res.ok) return await res.text()
    if (res.status !== 503 || attempt >= RETRY_MS.length) throw new Error(`subtitles: HTTP ${res.status} for ${url}`)
    await pause(RETRY_MS[attempt]!, signal)
  }
}

export interface FeedOptions {
  video: HTMLVideoElement
  segments: SubtitleSegments
  /** Ends the feed: every request stops, and nothing more is reported. */
  signal: AbortSignal
  /** The script header (`header_url`), before any segment. */
  onHeader?: (text: string) => void
  /** One segment's text, once per feed. Returns how many cues it holds. */
  onSegment: (text: string) => number
  /** The subtitles could not be loaded. Called at most once per feed. */
  onFail: () => void
}

/** Starts a feed. It runs until `signal` aborts. */
export function startFeed({ video, segments, signal, onHeader, onSegment, onFail }: FeedOptions): void {
  const entry = cacheFor(segments.segment_url)
  const lookback = segments.lookback_ms / 1000
  const urlOf = (pos: number) => segments.segment_url.replaceAll('{index}', String(ranges[pos]!.index))
  let ranges: SegmentRange[] = []
  let failed = false
  const fail = () => {
    if (failed || signal.aborted) return
    failed = true
    onFail()
  }

  const delivered = new Set<number>()
  let cues = 0
  let covered = 0
  const deliver = (pos: number, text: string) => {
    if (signal.aborted || delivered.has(pos)) return
    delivered.add(pos)
    cues += onSegment(text)
    const range = ranges[pos]
    if (range) covered += range.end - range.start
    // The empty rule: the segments fetched so far hold zero cues in total AND those fetched segments together cover at least
    // 10 minutes of media. It must not fire on a silent opening: a show or film with no words in its first minutes has
    // fetched far less than 10 minutes of segments when the viewer is a few minutes in.
    if (cues === 0 && covered >= EMPTY_SPAN) fail()
  }

  const inFlight = new Set<number>()
  const broken = new Set<number>()
  let queue: number[] = []
  const pump = () => {
    while (inFlight.size < MAX_IN_FLIGHT && queue.length) {
      const pos = queue.shift()!
      inFlight.add(pos)
      fetchText(urlOf(pos), signal)
        .then(
          (text) => { entry.texts.set(pos, text); deliver(pos, text) },
          () => { if (signal.aborted) return; broken.add(pos); fail() },
        )
        .finally(() => { inFlight.delete(pos); if (!signal.aborted) pump() })
    }
  }
  const evaluate = () => {
    queue = []
    for (const pos of wanted(ranges, video.currentTime, lookback)) {
      const text = entry.texts.get(pos)
      if (text !== undefined) deliver(pos, text)
      else if (!inFlight.has(pos) && !broken.has(pos)) queue.push(pos)
    }
    pump()
  }

  // `loadedmetadata` is left out: the player seeks to the resume point in its own handler of it, and the `seeking` that follows
  // gives the right playhead. A stream that starts at zero is read on `loadeddata`.
  const events = ['timeupdate', 'seeking', 'seeked', 'play', 'loadeddata']
  signal.addEventListener('abort', () => { for (const e of events) video.removeEventListener(e, evaluate) }, { once: true })

  void (async () => {
    let header: string | undefined
    try {
      const playlist = entry.ranges ?? fetchText(segments.playlist_url, signal).then((text) => (entry.ranges = parsePlaylist(text)))
      const head = segments.header_url === undefined ? undefined : entry.header ?? fetchText(segments.header_url, signal).then((text) => (entry.header = text))
      ;[ranges, header] = await Promise.all([playlist, head])
    } catch {
      fail()
      return
    }
    if (signal.aborted) return
    if (header !== undefined) onHeader?.(header)
    for (const [pos, text] of [...entry.texts].sort(([a], [b]) => a - b)) deliver(pos, text)
    for (const e of events) video.addEventListener(e, evaluate)
    // Before the stream's metadata the playhead is not yet where the picture will start.
    if (video.readyState >= HTMLMediaElement.HAVE_METADATA) evaluate()
  })()
}
