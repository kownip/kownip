import { describe, expect, test } from 'vitest'
import {
  acquisitionTiming, activityLabel, ago, bytes, downloadedLine, duration, episodeActivity, laneText, pollInterval, requestedLine, scopeLine,
  type DownloadLive, type TitleAcquisition, type TitleAcquisitionGrab, type TitleAcquisitionRequest,
} from './acquisition'

const NOW = Date.parse('2026-11-27T12:00:00Z')

const req = (over: Partial<TitleAcquisitionRequest> = {}): TitleAcquisitionRequest => ({
  id: 'r1', state: 'wanted', user_id: 'u2', requested_by: 'Sam', mine: false, created_at: '2026-11-27T10:00:00Z', searched_at: null, ...over,
})
const live = (over: Partial<DownloadLive> = {}): DownloadLive => ({
  status: 'downloading', total_bytes: 1_400_000_000, remaining_bytes: 810_000_000, eta_seconds: 240, message: null, seeding: false, ...over,
})
const grab = (over: Partial<TitleAcquisitionGrab> = {}): TitleAcquisitionGrab => ({
  id: 'g1', state: 'downloading', release_title: 'Show.S01E02.1080p', indexer_name: 'NZBgeek', client_name: 'SABnzbd', protocol: 'usenet',
  size: 1_400_000_000, quality: 'WEBDL-1080p', created_at: '2026-11-27T11:50:00Z', message: null, live: live(), client_error: null, can_pause: true, ...over,
})
const item = (over: Partial<TitleAcquisition> = {}): TitleAcquisition => ({ season: 1, episodes: [2], request: null, grab: null, ...over })

describe('episodeActivity', () => {
  test('nothing matches: null', () => {
    expect(episodeActivity([item({ episodes: [3] })], 1, 2, false)).toBeNull()
    expect(episodeActivity([item({ season: 2 })], 1, 2, false)).toBeNull()
    expect(episodeActivity([], 1, 2, false)).toBeNull()
  })

  test('an item with no episodes covers the whole season', () => {
    const a = episodeActivity([item({ episodes: [], request: req() })], 1, 7, false)
    expect(a?.kind).toBe('searching')
    expect(episodeActivity([item({ episodes: [], request: req() })], 2, 7, false)).toBeNull()
  })

  test('a film matches the item with no season', () => {
    expect(episodeActivity([item({ season: null, episodes: [], request: req({ state: 'pending' }) })], null, null, false)?.kind).toBe('requested')
  })

  test('an item with a grab wins over one with only a request', () => {
    const items = [item({ episodes: [], request: req() }), item({ grab: grab() })]
    expect(episodeActivity(items, 1, 2, false)?.kind).toBe('downloading')
  })

  test('requests without a grab: pending is requested, wanted is searching, grabbed is queued', () => {
    expect(episodeActivity([item({ request: req({ state: 'pending' }) })], 1, 2, false)?.kind).toBe('requested')
    expect(episodeActivity([item({ request: req({ state: 'wanted' }) })], 1, 2, false)?.kind).toBe('searching')
    expect(episodeActivity([item({ request: req({ state: 'grabbed' }) })], 1, 2, false)?.kind).toBe('queued')
  })

  test('a completed grab (or a completed client status) is importing, before anything else', () => {
    expect(episodeActivity([item({ grab: grab({ state: 'completed', live: live({ status: 'paused' }) }) })], 1, 2, false)?.kind).toBe('importing')
    expect(episodeActivity([item({ grab: grab({ live: live({ status: 'completed' }) }) })], 1, 2, false)?.kind).toBe('importing')
  })

  test('an import_failed grab shows its message, and wins over a completed client status', () => {
    const a = episodeActivity([item({ grab: grab({ state: 'import_failed', message: 'No episode matches', live: live({ status: 'completed' }) }) })], 1, 2, false)!
    expect(a).toMatchObject({ kind: 'import_failed', message: 'No episode matches' })
    expect(activityLabel(a)).toBe('Import failed')
    expect(a.progress).toBeUndefined()
  })

  test('paused, warning and failed client states', () => {
    const paused = episodeActivity([item({ grab: grab({ live: live({ status: 'paused' }) }) })], 1, 2, false)!
    expect(paused.kind).toBe('paused')
    expect(paused.progress).toBeCloseTo(0.4214, 3)
    const stalled = episodeActivity([item({ grab: grab({ live: live({ status: 'warning', message: 'No seeds' }) }) })], 1, 2, false)!
    expect(stalled).toMatchObject({ kind: 'stalled', message: 'No seeds' })
    expect(stalled.progress).toBeDefined()
    expect(episodeActivity([item({ grab: grab({ live: live({ status: 'failed', message: 'CRC error' }), message: 'other' }) })], 1, 2, false)).toMatchObject({ kind: 'failed', message: 'CRC error' })
    expect(episodeActivity([item({ grab: grab({ live: live({ status: 'failed' }), message: 'Import failed' }) })], 1, 2, false)).toMatchObject({ kind: 'failed', message: 'Import failed' })
  })

  test('downloading maths: progress, eta and speed', () => {
    const a = episodeActivity([item({ grab: grab() })], 1, 2, false)!
    expect(a.kind).toBe('downloading')
    expect(a.progress).toBeCloseTo(1 - 810 / 1400, 6)
    expect(a.downloadedBytes).toBe(590_000_000)
    expect(a.etaSeconds).toBe(240)
    expect(a.speed).toBe(810_000_000 / 240)
  })

  test('downloading maths with missing numbers: no progress, no speed', () => {
    const noTotal = episodeActivity([item({ grab: grab({ live: live({ total_bytes: null }) }) })], 1, 2, false)!
    expect(noTotal.progress).toBeUndefined()
    expect(noTotal.speed).toBeDefined()
    const noRemaining = episodeActivity([item({ grab: grab({ live: live({ remaining_bytes: null }) }) })], 1, 2, false)!
    expect(noRemaining.progress).toBeUndefined()
    expect(noRemaining.speed).toBeUndefined()
    const noEta = episodeActivity([item({ grab: grab({ live: live({ eta_seconds: null }) }) })], 1, 2, false)!
    expect(noEta.etaSeconds).toBeUndefined()
    expect(noEta.speed).toBeUndefined()
    const zeroEta = episodeActivity([item({ grab: grab({ live: live({ eta_seconds: 0 }) }) })], 1, 2, false)!
    expect(zeroEta.speed).toBeUndefined()
    const done = episodeActivity([item({ grab: grab({ live: live({ remaining_bytes: 0 }) }) })], 1, 2, false)!
    expect(done.progress).toBe(1)
    expect(done.speed).toBeUndefined()
  })

  test('any other grab is queued, with the client error as its note', () => {
    expect(episodeActivity([item({ grab: grab({ state: 'grabbed', live: null, client_error: 'Client offline' }) })], 1, 2, false)).toMatchObject({ kind: 'queued', message: 'Client offline' })
    expect(episodeActivity([item({ grab: grab({ live: live({ status: 'queued' }) }) })], 1, 2, false)?.kind).toBe('queued')
  })

  test('an owned episode: upgrading with a grab, nothing with only a request', () => {
    expect(episodeActivity([item({ grab: grab() })], 1, 2, true)).toMatchObject({ kind: 'downloading', upgrading: true })
    expect(episodeActivity([item({ grab: grab() })], 1, 2, false)?.upgrading).toBe(false)
    expect(episodeActivity([item({ request: req() })], 1, 2, true)).toBeNull()
  })
})

test('the list is read every 5 s while anything is on the way, and not at all when nothing is', () => {
  expect(acquisitionTiming.pollMs).toBe(5000)
  expect(pollInterval({ items: [item({ request: req() })] })).toBe(5000)
  expect(pollInterval({ items: [] })).toBe(false)
  expect(pollInterval(undefined)).toBe(false)
})

describe('words', () => {
  test('sizes, durations and ages', () => {
    expect(bytes(590_000_000)).toBe('590 MB')
    expect(bytes(1_400_000_000)).toBe('1.4 GB')
    expect(bytes(512)).toBe('512 B')
    expect(duration(240)).toBe('4 min')
    expect(duration(3900)).toBe('1 h 5 min')
    expect(duration(20)).toBe('under 1 min')
    expect(ago('2026-11-27T11:48:00Z', NOW)).toBe('12 min ago')
    expect(ago('2026-11-27T10:00:00Z', NOW)).toBe('2 h ago')
    expect(ago('2026-11-27T11:59:30Z', NOW)).toBe('just now')
  })

  test('labels and lines', () => {
    const down = episodeActivity([item({ grab: grab(), request: req({ mine: true, created_at: '2026-11-27T11:48:00Z' }) })], 1, 2, false)!
    expect(activityLabel(down)).toBe('Downloading 42%')
    expect(downloadedLine(down)).toBe('590 MB of 1.4 GB')
    expect(requestedLine(down, NOW)).toBe('by you · 12 min ago')
    expect(laneText(down, NOW)).toEqual({ label: 'Downloading 42%', side: '4 min left', sub: '590 MB of 1.4 GB · 3.4 MB/s' })
    const up = episodeActivity([item({ grab: grab() })], 1, 2, true)!
    expect(activityLabel(up)).toBe('Upgrading 42%')
    expect(requestedLine(up, NOW)).toBe('Automatic search')
    const theirs = episodeActivity([item({ request: req({ state: 'pending' }) })], 1, 2, false)!
    expect(requestedLine(theirs, NOW)).toBe('by Sam · 2 h ago')
    expect(activityLabel(episodeActivity([item({ grab: grab({ live: live({ status: 'paused' }) }) })], 1, 2, false)!)).toBe('Paused · 42%')
  })

  test('scope', () => {
    expect(scopeLine(item())).toBe('This episode')
    expect(scopeLine(item({ episodes: [] }))).toBe('Season 1')
    expect(scopeLine(item({ episodes: [1, 2, 3] }))).toBe('3 episodes')
    expect(scopeLine(item({ season: null, episodes: [] }))).toBe('This movie')
  })
})
