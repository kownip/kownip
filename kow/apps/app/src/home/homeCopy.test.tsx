import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, renderHook, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import { forgetUnsaved } from '@kow/shared'
import { dropCachedTitle, homeScope, readHomeCopy, saveHomeCopy, type HomeCopy } from './homeCopy'
import type { Title } from './model'
import { useContinueWatching, useDeferredRows, useHomeRows } from './useHomeRows'
import { useSaveHomeCopy } from './useSaveHomeCopy'

const PREFIX = 'kow.home.copy:'
const A = 'https://moss.test:alice'
let client: QueryClient
const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>

const card = (id: string, extra: Partial<Title> = {}): Title => ({ id, title: id, year: 2020, kind: 'movie', genres: [], hue: 1, meta: '', ...extra })
const moss = (id: string) => ({ id, title: id, kind: 'movie', genres: [], playable: true })
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
const doc = (over: Partial<HomeCopy> = {}): HomeCopy => ({ v: 1, at: Date.now(), fixed: { just_added: [card('Old')], top_rated: [] }, shelves: [], deferred: {}, heroes: {}, ...over })
const seed = (scope: string, value: unknown) => localStorage.setItem(PREFIX + scope, typeof value === 'string' ? value : JSON.stringify(value))
const stored = (scope: string): HomeCopy => JSON.parse(localStorage.getItem(PREFIX + scope)!)
const copyWrites = (set: { mock: { calls: unknown[][] } }) => set.mock.calls.filter(([key]) => String(key).startsWith(PREFIX)).length

/** moss answers for Home: the fixed rows, the libraries and the collections. */
function mossAnswers(over: { rows?: Record<string, unknown[]>; libraries?: { id: string; name: string }[]; fail?: boolean } = {}) {
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const path = String(url)
    if (over.fail) return json({}, 500)
    if (path.includes('/continue-watching')) return json({ items: [] })
    if (path.includes('/rows/')) return json({ items: over.rows?.[/rows\/(\w+)/.exec(path)![1]!] ?? [], next_cursor: null })
    if (path.includes('/collections')) return json({ items: [] })
    if (path.includes('/libraries')) return json({ items: over.libraries ?? [] })
    return json({})
  }))
}

/** What Home's top level does with the copy. */
const useHome = (scope: string) => {
  useSaveHomeCopy(scope)
  const resuming = useContinueWatching(scope)
  return { ...useHomeRows(scope), shelves: useDeferredRows(scope), resuming }
}

beforeEach(() => { client = new QueryClient({ defaultOptions: { queries: { retry: false } } }) })
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
  localStorage.clear()
  forgetUnsaved()
})

test('an empty, damaged, old or wrong copy reads as none, and a row with one bad card is left out', () => {
  expect(readHomeCopy(A)).toBeUndefined()
  for (const bad of ['', '{nope', '[]', 'null', '7', JSON.stringify({ ...doc(), v: 2 }), JSON.stringify({ ...doc(), at: 'now' }), JSON.stringify({ ...doc(), shelves: 'x' }),
    JSON.stringify(doc({ at: Date.now() - 25 * 60 * 60 * 1000 }))]) {
    seed(A, bad)
    expect(readHomeCopy(A)).toBeUndefined()
  }
  seed(A, { ...doc(), fixed: { just_added: [card('Ok')], top_rated: [card('Ok'), { id: 7 }] }, shelves: [{ id: 'l1', name: 'Films', kind: 'library' }, { id: 'x' }] })
  expect(readHomeCopy(A)?.fixed).toEqual({ just_added: [card('Ok')] })
  expect(readHomeCopy(A)?.shelves).toEqual([{ id: 'l1', name: 'Films', kind: 'library' }])
})

test('a saved copy reads back, and another user or another server has its own', () => {
  saveHomeCopy(A, { fixed: { just_added: [card('Mine')] }, shelves: [], deferred: {} })
  expect(readHomeCopy(A)?.fixed.just_added?.[0]?.id).toBe('Mine')
  expect(readHomeCopy('https://moss.test:bob')).toBeUndefined()
  expect(readHomeCopy('https://other.test:alice')).toBeUndefined()
  expect(homeScope('alice')).not.toBe(homeScope('bob'))
  expect(homeScope('alice')).toContain('alice')
  const { result } = renderHook(() => useHomeRows('https://moss.test:bob'), { wrapper })
  expect(result.current.rows).toEqual([])
})

test('blocked and full storage never throw, and a copy that could not be saved still holds for the visit', () => {
  vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('blocked') })
  expect(readHomeCopy(A)).toBeUndefined()
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new DOMException('full', 'QuotaExceededError') })
  expect(() => saveHomeCopy(A, { fixed: { just_added: [card('Kept')] }, shelves: [], deferred: {} })).not.toThrow()
  expect(readHomeCopy(A)?.fixed.just_added?.[0]?.id).toBe('Kept')
  expect(() => dropCachedTitle('Kept')()).not.toThrow()
})

test('the copy has a maximum size: the last shelves go first, the fixed rows stay', () => {
  const fat = (id: string) => Array.from({ length: 8 }, (_, i) => card(`${id}-${i}`, { title: 'x'.repeat(2_000) }))
  const deferred = Object.fromEntries(Array.from({ length: 20 }, (_, i) => [`library:${i}`, fat(`l${i}`)]))
  const shelves = Array.from({ length: 40 }, (_, i) => ({ id: String(i), name: `S${i}`, kind: 'library' as const }))
  saveHomeCopy(A, { fixed: { just_added: fat('fixed') }, shelves, deferred })
  const raw = localStorage.getItem(PREFIX + A)!
  expect(raw.length * 2).toBeLessThanOrEqual(256 * 1024)
  const copy = stored(A)
  expect(copy.fixed.just_added).toHaveLength(8)
  expect(copy.shelves).toHaveLength(32)
  const kept = Object.keys(copy.deferred)
  expect(kept.length).toBeGreaterThan(0)
  expect(kept.length).toBeLessThan(20)
  expect(kept).toEqual(Object.keys(deferred).slice(0, kept.length))
})

test('the old per-row keys are deleted once, at the first write', async () => {
  vi.resetModules()
  const { saveHomeCopy: save } = await import('./homeCopy') // a new page load: nothing was deleted yet
  localStorage.setItem('kow.home.rows.v1:https://moss.test:alice', '{"fixed:just_added":{"updated":1,"items":[]}}')
  localStorage.setItem('kow.pins', '[]')
  save(A, { fixed: { just_added: [card('A')] }, shelves: [], deferred: {} })
  expect(Object.keys(localStorage).filter((k) => k.startsWith('kow.home.rows.v1:'))).toEqual([])
  expect(localStorage.getItem('kow.pins')).toBe('[]')
  localStorage.setItem('kow.home.rows.v1:late', '{}')
  save(A, { fixed: { just_added: [card('B')] }, shelves: [], deferred: {} })
  expect(localStorage.getItem('kow.home.rows.v1:late')).toBe('{}')
})

test('saved rows paint before moss answers, and the answer replaces them', async () => {
  seed(A, doc())
  mossAnswers({ rows: { just_added: [moss('New'), moss('Newer')] } })
  const { result } = renderHook(() => useHomeRows(A), { wrapper })
  expect(result.current.rows.map((r) => r.items.map((t) => t.id))).toEqual([['Old']])
  expect(globalThis.fetch).toHaveBeenCalledTimes(2) // refreshed at once: both rows ask moss
  await waitFor(() => expect(result.current.rows[0]?.items.map((t) => t.id)).toEqual(['New', 'Newer']))
})

test('the saved shelves stand in until moss has answered for the libraries and the collections, then give way', async () => {
  seed(A, doc({ shelves: [{ id: 'l1', name: 'Films', kind: 'library', to: '/library/l1' }, { id: 'l9', name: 'Gone', kind: 'library', to: '/library/l9' }] }))
  mossAnswers({ libraries: [{ id: 'l1', name: 'Films' }] })
  const { result } = renderHook(() => useHome(A), { wrapper })
  expect(result.current.shelves.map((s) => s.name)).toEqual(['Films', 'Gone'])
  await waitFor(() => expect(result.current.shelves.map((s) => s.name)).toEqual(['Films']))
})

test('a whole load is one write, and it holds what Home has now: a gone library and an empty row leave the copy', async () => {
  seed(A, doc({ shelves: [{ id: 'l9', name: 'Gone', kind: 'library' }], deferred: { 'library:l9': [card('Stale')] }, fixed: { just_added: [card('Old')], top_rated: [card('Stale2')] } }))
  mossAnswers({ rows: { just_added: Array.from({ length: 12 }, (_, i) => moss(`New${i}`)), top_rated: [] }, libraries: [{ id: 'l1', name: 'Films' }] })
  const set = vi.spyOn(Storage.prototype, 'setItem')
  renderHook(() => useHome(A), { wrapper })
  await waitFor(() => expect(copyWrites(set)).toBe(1))
  await new Promise((resolve) => setTimeout(resolve, 900))
  expect(copyWrites(set)).toBe(1)
  const copy = stored(A)
  expect(copy.fixed.just_added?.map((t) => t.id)).toEqual(Array.from({ length: 8 }, (_, i) => `New${i}`)) // the first eight of the twelve
  expect(copy.fixed.top_rated).toEqual([])
  expect(copy.shelves).toEqual([{ id: 'l1', name: 'Films', kind: 'library', to: '/library/l1' }])
  expect(copy.deferred).toEqual({})
  expect(JSON.stringify(copy)).not.toContain('Stale')
})

test('the same answers a second time write nothing', async () => {
  mossAnswers({ rows: { just_added: Array.from({ length: 12 }, (_, i) => moss(`New${i}`)) } })
  const first = renderHook(() => useHome(A), { wrapper })
  await waitFor(() => expect(localStorage.getItem(PREFIX + A)).not.toBeNull())
  first.unmount()
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const set = vi.spyOn(Storage.prototype, 'setItem')
  const second = renderHook(() => useHome(A), { wrapper })
  await waitFor(() => expect(second.result.current.ready).toBe(true))
  await new Promise((resolve) => setTimeout(resolve, 900))
  expect(copyWrites(set)).toBe(0)
})

test('a visit that failed keeps the copy it found', async () => {
  const before = doc()
  seed(A, before)
  mossAnswers({ fail: true })
  const set = vi.spyOn(Storage.prototype, 'setItem')
  const { result } = renderHook(() => useHome(A), { wrapper })
  await waitFor(() => expect(client.isFetching()).toBe(0))
  await new Promise((resolve) => setTimeout(resolve, 900))
  expect(copyWrites(set)).toBe(0)
  expect(stored(A)).toEqual(before)
  expect(result.current.rows.map((r) => r.items[0]?.id)).toEqual(['Old'])
})

test('a title that is dropped leaves every saved copy, and comes back when the drop is undone', () => {
  saveHomeCopy(A, { fixed: { just_added: [card('t1'), card('t2')] }, shelves: [], deferred: { 'library:l1': [card('t1')] } })
  saveHomeCopy('https://moss.test:bob', { fixed: { just_added: [card('t1')] }, shelves: [], deferred: {} })
  const restore = dropCachedTitle('t1')
  expect(readHomeCopy(A)?.fixed.just_added?.map((t) => t.id)).toEqual(['t2'])
  expect(readHomeCopy(A)?.deferred['library:l1']).toEqual([])
  expect(readHomeCopy('https://moss.test:bob')?.fixed.just_added).toEqual([])
  restore()
  expect(readHomeCopy(A)?.fixed.just_added?.map((t) => t.id)).toEqual(['t1', 't2'])
  expect(readHomeCopy('https://moss.test:bob')?.fixed.just_added?.map((t) => t.id)).toEqual(['t1'])
})

const resuming = (id: string, playId: string): Title => card(id, { kind: 'series', playId, resume: { label: 'S1 E2', pos: 0.5, left: '10 min left' } })

test('Continue watching and the heroes read back checked: a card without its item or place is not shown, a bad hero is left out', () => {
  seed(A, { ...doc(), continue: [resuming('s1', 'e1')], heroes: { 'series:s1': { tagline: 'T', logo: '/l.png' }, 'movie:m1': { tagline: 7 }, 'movie:m2': 'x' } })
  expect(readHomeCopy(A)?.continue?.[0]?.playId).toBe('e1')
  expect(readHomeCopy(A)?.heroes).toEqual({ 'series:s1': { tagline: 'T', logo: '/l.png' } })
  seed(A, { ...doc(), continue: [resuming('s1', 'e1'), card('m1')] })
  expect(readHomeCopy(A)?.continue).toBeUndefined() // a list with one bad card is not used: Home waits for moss
  seed(A, doc()) // a copy from before Continue watching was saved
  expect(readHomeCopy(A)?.continue).toBeUndefined()
  expect(readHomeCopy(A)?.heroes).toEqual({})
})

test('a long overview is cut, and the heroes go before Continue watching when the copy is too big', () => {
  saveHomeCopy(A, { fixed: {}, shelves: [], deferred: {}, continue: [resuming('s1', 'e1')], heroes: { 'series:s1': { overview: 'x'.repeat(5_000) } } })
  expect(stored(A).heroes['series:s1']?.overview).toHaveLength(600)
  const heroes = Object.fromEntries(Array.from({ length: 16 }, (_, i) => [`movie:m${i}`, { overview: 'y'.repeat(600), tagline: 'z'.repeat(20_000) }]))
  saveHomeCopy(A, { fixed: {}, shelves: [], deferred: {}, continue: [resuming('s1', 'e1')], heroes })
  expect(localStorage.getItem(PREFIX + A)!.length * 2).toBeLessThanOrEqual(256 * 1024)
  expect(stored(A).continue).toHaveLength(1)
  expect(Object.keys(stored(A).heroes).length).toBeLessThan(16)
})

test('a dropped title leaves the saved Continue watching, as the title or as the item it plays, and its hero', () => {
  saveHomeCopy(A, { fixed: {}, shelves: [], deferred: {}, continue: [resuming('s1', 'e1'), resuming('s2', 'e2')], heroes: { 'series:s1': { tagline: 'a' }, 'series:s2': { tagline: 'b' } } })
  const restore = dropCachedTitle('s1')
  expect(readHomeCopy(A)?.continue?.map((t) => t.id)).toEqual(['s2'])
  expect(Object.keys(readHomeCopy(A)?.heroes ?? {})).toEqual(['series:s2'])
  restore()
  expect(readHomeCopy(A)?.continue?.map((t) => t.id)).toEqual(['s1', 's2'])
  dropCachedTitle('e2')
  expect(readHomeCopy(A)?.continue?.map((t) => t.id)).toEqual(['s1'])
})
