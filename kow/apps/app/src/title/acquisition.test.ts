import { describe, expect, test } from 'vitest'
import {
  acquisitionTiming, activityLabel, ago, barMode, bytes, detailLine, downloadedLine, duration, episodesLine, etaLine, episodeActivity, laneText, pollInterval, requestedLine, scopeLine, until,
  type DownloadLive, type TitleAcquisition, type TitleAcquisitionGrab, type TitleAcquisitionRequest,
} from './acquisition'

const NOW = Date.parse('2026-11-27T12:00:00Z')

const req = (over: Partial<TitleAcquisitionRequest> = {}): TitleAcquisitionRequest => ({
  id: 'r1', state: 'wanted', user_id: 'u2', requested_by: 'Sam', mine: false, created_at: '2026-11-27T10:00:00Z', searched_at: null, searching: false, reason: null, next_search_at: null,
  job_id: null, episodes_total: null, episodes_covered: null, ...over,
})
const live = (over: Partial<DownloadLive> = {}): DownloadLive => ({
  status: 'downloading', total_bytes: 1_400_000_000, remaining_bytes: 810_000_000, eta_seconds: 240, message: null, seeding: false, step: null, step_percent: null, ...over,
})
const grab = (over: Partial<TitleAcquisitionGrab> = {}): TitleAcquisitionGrab => ({
  id: 'g1', state: 'downloading', imported_at: null, release_title: 'Show.S01E02.1080p', indexer_name: 'NZBgeek', client_name: 'SABnzbd', protocol: 'usenet',
  size: 1_400_000_000, quality: 'webdl-1080p', quality_name: 'WEBDL-1080p', created_at: '2026-11-27T11:50:00Z', message: null, live: live(), client_error: null, can_pause: true, episodes: [], researching: false, ...over,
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
    expect(a?.kind).toBe('not_found')
    expect(episodeActivity([item({ episodes: [], request: req() })], 2, 7, false)).toBeNull()
  })

  test('a season grab applies only to the episodes its release holds', () => {
    // A whole-season request whose grab is a single S03E05 release: E8 has no status, E5 has the grab's.
    const items = [item({ season: 3, episodes: [], request: req({ state: 'grabbed' }), grab: grab({ state: 'import_failed', episodes: [5] }) })]
    expect(episodeActivity(items, 3, 5, false)?.kind).toBe('import_failed')
    expect(episodeActivity(items, 3, 8, false)).toBeNull()
  })

  test('a season grab with no known episodes still covers the whole season', () => {
    const items = [item({ season: 3, episodes: [], grab: grab({ state: 'import_failed', episodes: [] }) })]
    expect(episodeActivity(items, 3, 8, false)?.kind).toBe('import_failed')
  })

  test('a season request without a grab covers the whole season', () => {
    expect(episodeActivity([item({ season: 3, episodes: [], request: req() })], 3, 8, false)?.kind).toBe('not_found')
  })

  test('a series request with no season covers every season but the specials until moss splits it', () => {
    const items = [item({ season: null, episodes: [], request: req({ state: 'pending' }) })]
    const a = episodeActivity(items, 2, 4, false)
    expect(a?.kind).toBe('requested')
    expect(scopeLine(a!.item, a!.series)).toBe('All seasons')
    expect(episodeActivity(items, 0, 1, false)).toBeNull()
  })

  test('a film matches the item with no season', () => {
    expect(episodeActivity([item({ season: null, episodes: [], request: req({ state: 'pending' }) })], null, null, false)?.kind).toBe('requested')
  })

  test('an item with a grab wins over one with only a request', () => {
    const items = [item({ episodes: [], request: req() }), item({ grab: grab() })]
    expect(episodeActivity(items, 1, 2, false)?.kind).toBe('downloading')
  })

  test('requests without a grab: pending, wanted while a search runs, wanted between searches, grabbed', () => {
    expect(episodeActivity([item({ request: req({ state: 'pending' }) })], 1, 2, false)?.kind).toBe('requested')
    expect(episodeActivity([item({ request: req({ state: 'wanted', searching: true }) })], 1, 2, false)?.kind).toBe('searching')
    expect(episodeActivity([item({ request: req({ state: 'wanted', searching: false }) })], 1, 2, false)?.kind).toBe('not_found')
    expect(episodeActivity([item({ request: req({ state: 'grabbed' }) })], 1, 2, false)?.kind).toBe('queued')
  })

  test('a completed grab (or a completed client status) is importing, before anything else', () => {
    expect(episodeActivity([item({ grab: grab({ state: 'completed', live: live({ status: 'paused' }) }) })], 1, 2, false)?.kind).toBe('importing')
    expect(episodeActivity([item({ grab: grab({ live: live({ status: 'completed' }) }) })], 1, 2, false)?.kind).toBe('importing')
    expect(episodeActivity([item({ grab: grab({ state: 'importing', live: null }) })], 1, 2, false)?.kind).toBe('importing')
  })

  test('an imported grab is adding to the library, whatever the client says', () => {
    const a = episodeActivity([item({ request: req({ state: 'available' }), grab: grab({ state: 'imported', live: live({ status: 'completed' }), imported_at: '2026-11-27T11:59:00Z' }) })], 1, 2, false)!
    expect(a.kind).toBe('adding')
    expect(activityLabel(a)).toBe('Adding to library')
    expect(detailLine(a)).toBe('Reading the file…')
    expect(barMode(a)).toBe('indeterminate')
  })

  test('a checking release is verifying, with the step, its percent and the time left', () => {
    const a = episodeActivity([item({ grab: grab({ live: live({ status: 'checking', step: 'Reading PAR2', step_percent: 40, eta_seconds: 120 }) }) })], 1, 2, false)!
    expect(a).toMatchObject({ kind: 'verifying', progress: 0.4, message: 'Reading PAR2', etaSeconds: 120 })
    expect(activityLabel(a)).toBe('Verifying')
    expect(detailLine(a)).toBe('Reading PAR2 · 40% · 2 min left')
    expect(barMode(a)).toBe('progress')
    const unknown = episodeActivity([item({ grab: grab({ live: live({ status: 'checking', step: null, step_percent: null, eta_seconds: null }) }) })], 1, 2, false)!
    expect(unknown.progress).toBeUndefined()
    expect(detailLine(unknown)).toBe('Checking the release')
    expect(barMode(unknown)).toBe('indeterminate')
  })

  test('a wait for the Usenet provider shows the step and when it tries again, with no percent and a hatched bar', () => {
    const a = episodeActivity([item({ grab: grab({ live: live({ status: 'checking', step: 'Waiting for the Usenet provider', step_percent: 0, eta_seconds: 120 }) }) })], 1, 2, false)!
    expect(a).toMatchObject({ kind: 'verifying', providerWait: true, message: 'Waiting for the Usenet provider', etaSeconds: 120 })
    expect(a.progress).toBeUndefined()
    expect(activityLabel(a)).toBe('Verifying')
    expect(detailLine(a)).toBe('Waiting for the Usenet provider · retrying in 2 min')
    expect(etaLine(a)).toBe('retrying in 2 min')
    expect(barMode(a)).toBe('indeterminate')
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

  test('a failed grab moss searches again for shows Searching, with the failure and no grab to act on', () => {
    const failed = grab({ state: 'failed', live: null, can_pause: false, researching: true, message: 'Missing articles' })
    const a = episodeActivity([item({ grab: failed })], 1, 2, false)
    expect(a).toMatchObject({ kind: 'searching', grab: null, request: null, failure: 'Missing articles' })
    expect(detailLine(a!, NOW)).toBe('The last release failed · looking for another')
    expect(episodeActivity([item({ grab: { ...failed, message: null } })], 1, 2, false)?.failure).toBe('The release failed')
  })

  test('the release the new search found wins over the failed one', () => {
    const items = [item({ grab: grab({ id: 'gold', state: 'failed', live: null, researching: true }) }), item({ grab: grab({ id: 'gnew' }) })]
    expect(episodeActivity(items, 1, 2, false)).toMatchObject({ kind: 'downloading', grab: { id: 'gnew' } })
  })

  test('an owned episode shows nothing while a failed upgrade is searched again', () => {
    expect(episodeActivity([item({ grab: grab({ state: 'failed', live: null, researching: true }) })], 1, 2, true)).toBeNull()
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

  test('each stage: label, detail line and bar', () => {
    const at = (over: Partial<TitleAcquisition>) => episodeActivity([item(over)], 1, 2, false)!
    const stage = (a: ReturnType<typeof at>) => [activityLabel(a), detailLine(a, NOW), barMode(a)]
    expect(stage(at({ request: req({ state: 'pending' }) }))).toEqual(['Waiting for approval', 'Requested by Sam', 'none'])
    expect(stage(at({ request: req({ state: 'pending', mine: true }) }))).toEqual(['Waiting for approval', 'Requested by you', 'none'])
    expect(stage(at({ request: req({ state: 'pending', requested_by: null }) }))).toEqual(['Waiting for approval', '', 'none'])
    expect(stage(at({ request: req({ searching: true }) }))).toEqual(['Searching', 'Searching indexers…', 'indeterminate'])
    expect(stage(at({ request: req({ reason: 'no releases were found', next_search_at: '2026-11-27T17:00:00Z' }) })))
      .toEqual(['Not found yet', 'No releases were found · Tries again in 5 h', 'none'])
    expect(stage(at({ request: req() }))).toEqual(['Not found yet', 'Waiting for the next search', 'none'])
    expect(stage(at({ grab: grab({ state: 'grabbed', live: null }) }))).toEqual(['Sent to SABnzbd', 'Waiting in SABnzbd', 'none'])
    expect(stage(at({ grab: grab({ state: 'grabbed', live: null, client_error: 'Client offline' }) }))).toEqual(['Sent to SABnzbd', 'Client offline', 'none'])
    expect(stage(at({ grab: grab() }))).toEqual(['Downloading 42%', '590 MB of 1.4 GB · 3.4 MB/s', 'progress'])
    expect(stage(at({ grab: grab({ live: live({ status: 'paused' }) }) }))).toEqual(['Paused · 42%', '590 MB of 1.4 GB', 'progress'])
    expect(stage(at({ grab: grab({ live: live({ status: 'failed' }) }) }))).toEqual(['Download failed', 'The client stopped the download', 'none'])
    expect(stage(at({ grab: grab({ state: 'import_failed' }) }))).toEqual(['Import failed', 'The download could not be imported', 'none'])
    expect(stage(at({ grab: grab({ state: 'importing' }) }))).toEqual(['Importing', 'Adding the file to your library', 'indeterminate'])
    expect(stage(at({ grab: grab({ state: 'imported' }) }))).toEqual(['Adding to library', 'Reading the file…', 'indeterminate'])
  })

  test('a series request adds its episode count to the detail line; a film and a single episode do not', () => {
    const at = (over: Partial<TitleAcquisition>, season: number | null = 1, number: number | null = 2) => episodeActivity([item(over)], season, number, false)!
    const series = { episodes_total: 12, episodes_covered: 8 }
    // Partly found: Not found yet, the count first, then the reason and the next try in minutes.
    const partial = at({ episodes: [], request: req({ ...series, reason: 'No release found yet for 4 of 12 episodes (E2–E5)', next_search_at: '2026-11-27T12:10:00Z' }) })
    expect(activityLabel(partial)).toBe('Not found yet')
    expect(detailLine(partial, NOW)).toBe('8 of 12 episodes · No release found yet for 4 of 12 episodes (E2–E5) · Tries again in 10 min')
    // A download runs: the count after the download's numbers.
    const grabbed = at({ episodes: [], request: req({ ...series, state: 'grabbed' }), grab: grab() })
    expect(activityLabel(grabbed)).toBe('Downloading 42%')
    expect(detailLine(grabbed, NOW)).toBe('590 MB of 1.4 GB · 3.4 MB/s · 8 of 12 episodes')
    expect(detailLine(at({ episodes: [], request: req({ ...series, searching: true }) }), NOW)).toBe('8 of 12 episodes · Searching indexers…')
    // A film, and a request for one episode: no count.
    const film = at({ season: null, episodes: [], request: req({ state: 'grabbed' }), grab: grab() }, null, null)
    expect(detailLine(film, NOW)).toBe('590 MB of 1.4 GB · 3.4 MB/s')
    expect(detailLine(at({ request: req({ episodes_total: 1, episodes_covered: 0 }) }), NOW)).toBe('Waiting for the next search')
    expect(episodesLine(req())).toBe('')
    expect(episodesLine(req({ episodes_total: 12, episodes_covered: null }))).toBe('0 of 12 episodes')
  })

  test('the next search, from now', () => {
    expect(until('2026-11-27T12:12:00Z', NOW)).toBe('in 12 min')
    expect(until('2026-11-27T17:00:00Z', NOW)).toBe('in 5 h')
    expect(until('2026-11-29T12:00:00Z', NOW)).toBe('in 2 d')
    expect(until('2026-11-27T11:00:00Z', NOW)).toBe('soon')
  })

  test('scope', () => {
    expect(scopeLine(item())).toBe('This episode')
    expect(scopeLine(item({ episodes: [] }))).toBe('Season 1')
    expect(scopeLine(item({ episodes: [1, 2, 3] }))).toBe('3 episodes')
    expect(scopeLine(item({ season: null, episodes: [] }))).toBe('This movie')
  })
})
