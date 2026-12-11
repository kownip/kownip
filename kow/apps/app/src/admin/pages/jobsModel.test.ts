import { expect, test } from 'vitest'
import type { Job } from '../api/queries/jobs'
import type { Library } from '../api/queries/libraries'
import { jobTarget, progressView, resultSummary, searchLabel, searchOutcome, type SearchRecord } from './jobsModel'

const job = (over: Partial<Job>): Job => ({
  id: 'j1', kind: 'request-search', key: 'r1', state: 'running', priority: 'requested',
  created_at: '2026-01-01T00:00:00Z', tasks: { total: 0, done: 0, failed: 0 }, ...over,
}) as Job
const films = { id: 'a', name: 'Films' } as Library
const counts = { wanted: 12, searched: 4, grabbed: 3, nothing_found: 1, failed: 0 }
const episode = (over: Partial<SearchRecord> = {}): SearchRecord => ({ kind: 'episode', season: 1, episode: 4, outcome: 'no_results', ...over })

test('a job is named by its subject first, then its library, then a word for its kind', () => {
  expect(jobTarget(job({ subject: 'Show · Season 1' }), films)).toBe('Show · Season 1')
  expect(jobTarget(job({ kind: 'scan', subject: null }), films)).toBe('Films')
  expect(jobTarget(job({ kind: 'request-search' }), undefined)).toBe('A request')
  expect(jobTarget(job({ kind: 'title-search' }), undefined)).toBe('A title')
  expect(jobTarget(job({ kind: 'title-move' }), undefined)).toBe('A title')
  expect(jobTarget(job({ kind: 'metadata', key: 'changes:tmdb' }), undefined)).toBe('TMDB changes')
  expect(jobTarget(job({ kind: 'scan', key: 'gone' }), undefined)).toBe('Removed library')
})

test('a search in progress counts episodes when every search is for an episode, else items', () => {
  const eps = progressView(job({ progress: { ...counts, searches: [episode(), episode({ kind: 'season', episode: undefined })] } as never }))
  expect(eps).toEqual({ text: 'Searching · 4 of 12 episodes searched · 3 grabbed', bar: { done: 4, total: 12 } })
  const mixed = progressView(job({ progress: { ...counts, searches: [episode(), { kind: 'movie', outcome: 'grabbed' }] } as never }))
  expect(mixed?.text).toBe('Searching · 4 of 12 items searched · 3 grabbed')
  const wanted = progressView(job({ kind: 'wanted-missing', progress: { ...counts, titles: 2, skipped_recent: 0, skipped_in_flight: 0, titles_failed: 0, grabs: [] } as never }))
  expect(wanted?.text).toBe('Searching · 4 of 12 items searched · 3 grabbed')
  expect(progressView(job({ progress: { ...counts, wanted: 0, searched: 0, searches: [] } as never }))).toEqual({ text: 'Looking for what is wanted' })
})

test('a finished search sums up what it grabbed, did not find and failed', () => {
  expect(resultSummary(job({ result: { wanted: 13, searched: 13, grabbed: 3, nothing_found: 9, failed: 1, searches: [] } as never }))).toBe('3 grabbed · 9 not found · 1 failed')
  expect(resultSummary(job({ result: { wanted: 0, searched: 0, grabbed: 0, nothing_found: 0, failed: 0, searches: [] } as never }))).toBe('Nothing wanted')
  expect(resultSummary(job({ result: { wanted: 2, searched: 2, grabbed: 0, nothing_found: 0, failed: 0, searches: [] } as never }))).toBe('2 searched')
})

test('one search reads as what it was for and how it ended', () => {
  expect(searchLabel(episode())).toBe('S01E04')
  expect(searchLabel(episode({ kind: 'season', season: 2, episode: undefined }))).toBe('Season 2 pack')
  expect(searchLabel(episode({ kind: 'season', season: 0, episode: undefined }))).toBe('Specials pack')
  expect(searchLabel({ kind: 'movie', outcome: 'grabbed' })).toBe('Film')
  expect(searchOutcome(episode({ outcome: 'grabbed', release_title: 'Show.S01E04.1080p' }))).toBe('Grabbed: Show.S01E04.1080p')
  expect(searchOutcome(episode())).toBe('Not found')
  expect(searchOutcome(episode({ outcome: 'nothing_accepted' }))).toBe('Nothing accepted')
  expect(searchOutcome(episode({ outcome: 'grab_failed', message: 'client offline' }))).toBe('Grab failed: client offline')
})
