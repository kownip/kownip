import { expect, test } from 'vitest'
import { ApiError } from '@kow/shared'
import type { QualityProfile } from '../api/client'
import {
  DEFAULT_FORMATS, formatMegabytes, fromProfile, groupWithNext, limitText, moveItem, newDraft, problemWith, readLimits,
  refusalFor, renameGroup, setAllowed, setCutoff, sizeRange, summary, toInput, ungroup, type Draft,
} from './acquisitionModel'

const names: Record<string, string> = { a: 'A', b: 'B', c: 'C', d: 'D' }
const nameOf = (key: string) => names[key] ?? key
/** Best first: a, b, c, d. The cutoff is b. */
const draft = (over: Partial<Draft> = {}): Draft => ({
  name: 'P',
  items: ['a', 'b', 'c', 'd'].map((key) => ({ qualities: [key], allowed: true })),
  cutoff: 1,
  upgradeAllowed: true,
  formats: DEFAULT_FORMATS,
  ...over,
})
const order = (d: Draft) => d.items.map((i) => i.qualities.join('+')).join(' ')

test('a profile on the wire (worst first) reads best first, and writes back the same', () => {
  const wire: QualityProfile = {
    id: 'p1', name: 'HD', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-01T00:00:00Z', cutoff: 2, upgrade_allowed: false,
    items: [
      { qualities: ['d'], allowed: false },
      { name: 'Mid', qualities: ['b', 'c'], allowed: true },
      { qualities: ['a'], allowed: true },
    ],
    formats: DEFAULT_FORMATS,
  } as QualityProfile
  const d = fromProfile(wire)
  expect(order(d)).toBe('a b+c d')
  expect(d.cutoff).toBe(0)
  expect(d.items[1]!.name).toBe('Mid')
  const { name, items, cutoff, upgrade_allowed, formats } = toInput(d)
  expect({ name, items, cutoff, upgrade_allowed, formats }).toEqual({
    name: 'HD', items: wire.items, cutoff: 2, upgrade_allowed: false, formats: DEFAULT_FORMATS,
  })
})

test('a new draft holds every quality once, best first, with a valid cutoff', () => {
  const keys = ['unknown', 'sdtv', 'hdtv-720p', 'webdl-720p', 'webrip-720p', 'webdl-1080p', 'webrip-1080p', 'bluray-1080p', 'remux-2160p']
  const d = newDraft(keys.map((key) => ({ key })))
  expect(d.items.flatMap((i) => i.qualities).sort()).toEqual([...keys].sort())
  expect(d.items[0]!.qualities).toEqual(['remux-2160p'])
  expect(d.items[d.cutoff]!.name).toBe('WEB 1080p')
  expect(d.items.find((i) => i.qualities.includes('unknown'))!.allowed).toBe(false)
  expect(problemWith({ ...d, name: 'x' })).toBeUndefined()
})

test('moving an item keeps the cutoff on the same item', () => {
  const up = moveItem(draft(), 1, -1)
  expect(order(up)).toBe('b a c d')
  expect(up.cutoff).toBe(0)
  const swapped = moveItem(draft(), 0, 1)
  expect(order(swapped)).toBe('b a c d')
  expect(swapped.cutoff).toBe(0)
  const over = moveItem(draft(), 3, -2)
  expect(order(over)).toBe('a d b c')
  expect(over.cutoff).toBe(2)
  expect(moveItem(draft(), 0, -1)).toEqual(draft())
  expect(moveItem(draft(), 3, 1)).toEqual(draft())
})

test('refusing the cutoff item moves the cutoff to the nearest allowed one, worse first', () => {
  const d = setAllowed(draft(), 1, false)
  expect(d.items[1]!.allowed).toBe(false)
  expect(d.cutoff).toBe(2)
  const last = setAllowed(draft({ cutoff: 3 }), 3, false)
  expect(last.cutoff).toBe(2)
  expect(setAllowed(draft(), 2, false).cutoff).toBe(1)
})

test('the cutoff can only be an allowed item', () => {
  const d = setAllowed(draft(), 3, false)
  expect(setCutoff(d, 3).cutoff).toBe(1)
  expect(setCutoff(d, 0).cutoff).toBe(0)
})

test('grouping joins an item with the next one; ungrouping splits it again', () => {
  const grouped = groupWithNext(draft(), 1, nameOf)
  expect(order(grouped)).toBe('a b+c d')
  expect(grouped.items[1]!.name).toBe('B / C')
  expect(grouped.cutoff).toBe(1)
  const split = ungroup(grouped, 1)
  expect(order(split)).toBe('a b c d')
  expect(split.cutoff).toBe(2)
  expect(groupWithNext(draft(), 3, nameOf)).toEqual(draft())
  expect(ungroup(draft(), 0)).toEqual(draft())
})

test('the cutoff follows its item through grouping', () => {
  expect(groupWithNext(draft({ cutoff: 3 }), 1, nameOf).cutoff).toBe(2)
  expect(groupWithNext(draft({ cutoff: 0 }), 1, nameOf).cutoff).toBe(0)
  expect(ungroup(groupWithNext(draft({ cutoff: 0 }), 1, nameOf), 1).cutoff).toBe(0)
  expect(ungroup(groupWithNext(draft({ cutoff: 3 }), 1, nameOf), 1).cutoff).toBe(3)
})

test('a group takes a new name; a single item does not', () => {
  const grouped = groupWithNext(draft(), 0, nameOf)
  expect(renameGroup(grouped, 0, 'Top').items[0]!.name).toBe('Top')
  expect(renameGroup(draft(), 0, 'Top').items[0]!.name).toBeUndefined()
})

test('problemWith names the first mistake and the field it belongs to', () => {
  expect(problemWith(draft())).toBeUndefined()
  expect(problemWith(draft({ name: '  ' }))).toMatchObject({ field: 'name' })
  const none = draft({ items: draft().items.map((i) => ({ ...i, allowed: false })) })
  expect(problemWith(none)).toMatchObject({ field: 'items', text: 'Allow at least one quality.' })
  const bad = setAllowed(draft(), 1, false)
  expect(problemWith({ ...bad, cutoff: 1 })).toMatchObject({ field: 'items', text: 'Pick an allowed item as the cutoff.' })
  const blank = renameGroup(groupWithNext(draft(), 0, nameOf), 0, ' ')
  expect(problemWith(blank)).toMatchObject({ field: 'items', text: 'Give each group a name.' })
  const twins = groupWithNext(groupWithNext(draft(), 2, nameOf), 0, nameOf)
  expect(problemWith(renameGroup(renameGroup(twins, 0, 'Same'), 1, 'same'))).toMatchObject({ text: 'Two groups have the same name.' })
})

test('moss refusals map to the field they name', () => {
  const refuse = (code: string, details?: unknown) => refusalFor(new ApiError(400, code, 'message', details))
  expect(refuse('profile_name_taken')).toEqual({ field: 'name', text: 'Another profile has that name.' })
  expect(refuse('invalid_profile', { reason: 'empty_name' }).field).toBe('name')
  expect(refuse('invalid_profile', { reason: 'unnamed_group' }).field).toBe('items')
  expect(refuse('invalid_profile', { reason: 'cutoff_not_allowed' })).toEqual({ field: 'items', text: 'message' })
  expect(refuse('something_else').field).toBeUndefined()
  expect(refusalFor(new TypeError('network')).text).toMatch(/Is it running/)
})

test('the summary says what the profile takes and when it replaces a file', () => {
  expect(summary(draft(), nameOf)).toBe('Takes 4 qualities, up to A. Replaces a file with a better quality until it reaches B, then with a repack or a better format.')
  expect(summary(draft({ upgradeAllowed: false }), nameOf)).toContain('Nothing else replaces a file.')
  const one = draft({ items: [{ qualities: ['a'], allowed: true }], cutoff: 0 })
  expect(summary(one, nameOf)).toBe('Takes A. Replaces a file with a better quality until it reaches A, then with a repack or a better format.')
  const none = draft({ items: [{ qualities: ['a'], allowed: false }], cutoff: 0 })
  expect(summary(none, nameOf)).toBe('No quality is allowed, so this profile takes nothing.')
})

test('sizes read as people read them', () => {
  expect(formatMegabytes(850)).toBe('850 MB')
  expect(formatMegabytes(1024)).toBe('1 GB')
  expect(formatMegabytes(4300)).toBe('4.2 GB')
  expect(sizeRange({ min: 4, preferred: 30, max: 120 }, 45)).toBe('180 MB to 5.3 GB')
  expect(sizeRange({ min: 20, preferred: null, max: null }, 110)).toBe('From 2.1 GB')
  expect(sizeRange({ min: 0, preferred: null, max: null }, 110)).toBe('Any size')
  expect(limitText(null)).toBe('')
  expect(limitText(0)).toBe('')
  expect(limitText(12.345)).toBe('12.35')
})

test('size fields read to limits, or say why not', () => {
  expect(readLimits('4', '30', '120')).toEqual({ limits: { min: 4, preferred: 30, max: 120 } })
  expect(readLimits('', '', '')).toEqual({ limits: { min: 0, preferred: null, max: null } })
  expect(readLimits('4', '0', '0')).toEqual({ limits: { min: 4, preferred: null, max: null } })
  expect(readLimits('x', '', '')).toEqual({ error: 'Use a number of 0 or more.' })
  expect(readLimits('-1', '', '')).toEqual({ error: 'Use a number of 0 or more.' })
  expect(readLimits('50', '30', '')).toEqual({ error: 'The minimum is above the preferred size.' })
  expect(readLimits('50', '', '40')).toEqual({ error: 'The minimum is above the maximum.' })
  expect(readLimits('1', '50', '40')).toEqual({ error: 'The preferred size is above the maximum.' })
})
