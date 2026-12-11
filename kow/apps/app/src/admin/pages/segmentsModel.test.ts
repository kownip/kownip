import { describe, expect, it } from 'vitest'
import { budgetBytes, budgetText, candidatesBySource, formatTime, groupBySeason, parseTime, spansOf, timelineBlocks } from './segmentsModel'

describe('times', () => {
  it('reads seconds, m:ss and h:mm:ss, with decimals on the seconds', () => {
    expect(parseTime('90')).toBe(90_000)
    expect(parseTime('1:30')).toBe(90_000)
    expect(parseTime('1:02:03.25')).toBe(3_723_250)
    expect(parseTime(' 0:05 ')).toBe(5_000)
  })
  it('refuses what is not a time', () => {
    for (const t of ['', 'abc', '1:60', '1:61:00', '1::2', '-3', '1:2:3:4']) expect(parseTime(t)).toBeUndefined()
  })
  it('writes m:ss below an hour and h:mm:ss above, keeping ms that are not whole', () => {
    expect(formatTime(90_000)).toBe('1:30')
    expect(formatTime(3_723_000)).toBe('1:02:03')
    expect(formatTime(105_500)).toBe('1:45.5')
    expect(parseTime(formatTime(1_234_567))).toBe(1_234_567)
  })
})

describe('the edit form', () => {
  const row = (start: string, end = '', final = false) => ({ start, end, final })
  it('gives spans in time order, an empty end as the end of the file', () => {
    expect(spansOf([row('20:00'), row('1:00', '2:00')], 'credits', 1_500_000)).toEqual({ ok: true, spans: [
      { start_ms: 60_000, end_ms: 120_000, final: false }, { start_ms: 1_200_000, end_ms: null, final: false },
    ] })
  })
  it('keeps Final only on credits, and only once', () => {
    expect(spansOf([row('0:10', '0:50', true)], 'intro', null)).toMatchObject({ ok: true, spans: [{ final: false }] })
    expect(spansOf([row('1:00', '2:00', true), row('3:00', '', true)], 'credits', null)).toMatchObject({ ok: false, index: 1, field: 'final' })
  })
  it('names the first wrong row and field', () => {
    expect(spansOf([row('x')], 'intro', null)).toMatchObject({ ok: false, index: 0, field: 'start' })
    expect(spansOf([row('1:00', '0:30')], 'intro', null)).toMatchObject({ ok: false, field: 'end', message: 'The end must come after the start.' })
    expect(spansOf([row('1:00', '3:00'), row('2:00', '4:00')], 'intro', null)).toMatchObject({ ok: false, index: 1, message: 'Two spans overlap.' })
    expect(spansOf([row('1:00'), row('2:00', '4:00')], 'intro', null)).toMatchObject({ ok: false, index: 1, message: 'Two spans overlap.' })
    expect(spansOf([row('1:00', '30:00')], 'intro', 1_440_000)).toMatchObject({ ok: false, field: 'end', message: 'The file is 24:00 long.' })
  })
  it('sends an empty list to hide a kind', () => {
    expect(spansOf([], 'recap', null)).toEqual({ ok: true, spans: [] })
  })
})

it('groups the candidates of a kind by source', () => {
  const c = (source: 'introdb' | 'chapter' | 'fingerprint', kind: 'intro' | 'credits') => ({ source, kind, start_ms: 0, end_ms: 1, final: false, confidence: 1, stale: false })
  expect(candidatesBySource([c('introdb', 'intro'), c('chapter', 'credits'), c('fingerprint', 'intro'), c('introdb', 'intro')], 'intro').map(([s, l]) => [s, l.length]))
    .toEqual([['introdb', 2], ['fingerprint', 1]])
})

it('places segments on the bar of the file, and draws nothing without a length', () => {
  const s = { kind: 'credits' as const, start_ms: 900, end_ms: null, final: true, source: 'chapter' as const, confidence: 1, locked: false }
  expect(timelineBlocks([s], 1000)).toEqual([{ kind: 'credits', left: 90, width: 10, locked: false }])
  expect(timelineBlocks([s], null)).toEqual([])
})

it('reads the budget in GB, empty for no limit', () => {
  expect(budgetBytes('')).toBeNull()
  expect(budgetBytes('2,5')).toBe(2_500_000_000)
  expect(budgetBytes('0')).toBeUndefined()
  expect(budgetBytes('lots')).toBeUndefined()
  expect(budgetText(2_500_000_000)).toBe('2.5')
  expect(budgetText(null)).toBe('')
})

it('orders seasons by number and episodes by episode', () => {
  const e = (season_id: string, episode: number) => ({ season_id, episode })
  expect(groupBySeason([e('b', 2), e('a', 3), e('b', 1)], [{ id: 'a', number: 2, title: '' }, { id: 'b', number: 1, title: 'Season One' }]))
    .toEqual([{ seasonId: 'b', title: 'Season One', episodes: [e('b', 1), e('b', 2)] }, { seasonId: 'a', title: 'Season 2', episodes: [e('a', 3)] }])
})
