import { defineKey, defineKeys, getConfig, readRaw, readStored, storedKeys, writeRaw, writeStored, clearStored } from '@kow/shared'
import { APP_KEYS } from '../storageKeys'
import { MAX_ROW, type Title } from './model'
import type { DeferredRow } from './useHomeRows'

/** What the first screen of Home shows, saved so the next visit paints it before moss answers. It is always shown as
    old: every query it seeds loads again at once. Continue watching is not in it: its positions change with every
    minute watched, and a card that is old must never be played from. One document for each server and user. */
export interface HomeCopy {
  v: 1
  at: number
  /** The first cards of each moss row, by row id. */
  fixed: Record<string, Title[]>
  /** The library and collection shelves, in the order Home draws them. */
  shelves: DeferredRow[]
  /** The first cards of the shelves that loaded, by `kind:id`. */
  deferred: Record<string, Title[]>
}

const MAX_AGE = 24 * 60 * 60 * 1000
/** A copy that did not change is written again after this long, so it does not age out while it is still right. */
const REFRESH_MS = 60 * 60 * 1000
const MAX_SHELVES = 32
const MAX_BYTES = 256 * 1024

const isRecord = (v: unknown): v is Record<string, unknown> => !!v && typeof v === 'object' && !Array.isArray(v)
const isTitle = (v: unknown): v is Title => isRecord(v) && typeof v.id === 'string' && typeof v.title === 'string' && typeof v.year === 'number'
  && (v.kind === 'movie' || v.kind === 'series') && Array.isArray(v.genres) && v.genres.every((g) => typeof g === 'string') && typeof v.hue === 'number'
  && typeof v.meta === 'string' && (v.poster === undefined || typeof v.poster === 'string') && (v.playable === undefined || typeof v.playable === 'boolean')
const isShelf = (v: unknown): v is DeferredRow => isRecord(v) && typeof v.id === 'string' && typeof v.name === 'string'
  && (v.kind === 'library' || v.kind === 'collection') && (v.to === undefined || typeof v.to === 'string')

/** The rows that are whole: a row with one bad card is left out, not repaired. */
const rows = (raw: unknown): Record<string, Title[]> => isRecord(raw)
  ? Object.fromEntries(Object.entries(raw).filter((entry): entry is [string, Title[]] => Array.isArray(entry[1]) && entry[1].every(isTitle)).slice(0, MAX_SHELVES).map(([id, items]) => [id, items.slice(0, MAX_ROW)]))
  : {}

function parse(raw: unknown): HomeCopy | undefined {
  if (!isRecord(raw) || raw.v !== 1 || typeof raw.at !== 'number' || !Array.isArray(raw.shelves)) return undefined
  return { v: 1, at: raw.at, fixed: rows(raw.fixed), shelves: raw.shelves.filter(isShelf).slice(0, MAX_SHELVES), deferred: rows(raw.deferred) }
}

const homeCopyKey = defineKeys((scope: string) => defineKey<HomeCopy | null>(APP_KEYS.homeCopyPrefix + scope, null, parse))

/** Whose copy it is: the server and the user. Another user, or another server, has a key of its own. */
export const homeScope = (userId: string) => `${getConfig().apiBase || location.origin}:${userId}`

/** Removes the saved copies of every user of this server on this browser: the person who signs out may not be the only
    one who used it. Other servers' copies are not touched. */
export function forgetHomeCopies() {
  for (const key of storedKeys(APP_KEYS.homeCopyPrefix + homeScope(''))) clearStored({ key })
}

/** The saved copy, if there is a whole one that is not too old. */
export function readHomeCopy(scope: string): HomeCopy | undefined {
  const copy = readStored(homeCopyKey(scope))
  return copy && Date.now() - copy.at < MAX_AGE ? copy : undefined
}

let legacyDropped = false

/** Saves what Home shows now. The shelves of the copy are what Home has now, and the cards of the shelves that did not
    load this visit are gone: the copy only shrinks to the maximum size, by its last shelves. */
export function saveHomeCopy(scope: string, now: Pick<HomeCopy, 'fixed' | 'shelves' | 'deferred'>) {
  if (!legacyDropped) {
    legacyDropped = true
    for (const key of storedKeys(APP_KEYS.legacyHomeRowsPrefix)) clearStored({ key })
  }
  const next: HomeCopy = { v: 1, at: Date.now(), fixed: now.fixed, shelves: now.shelves.slice(0, MAX_SHELVES), deferred: { ...now.deferred } }
  const ids = Object.keys(next.deferred)
  const tooBig = () => JSON.stringify(next).length * 2 > MAX_BYTES
  while (tooBig() && ids.length) delete next.deferred[ids.pop()!]
  if (tooBig()) return
  const key = homeCopyKey(scope)
  const before = readStored(key)
  if (before && next.at - before.at < REFRESH_MS && JSON.stringify({ ...before, at: 0 }) === JSON.stringify({ ...next, at: 0 })) return
  writeStored(key, next)
}

/** Drops the title from every saved copy, for every server and user. Returns a function that puts the saved copies back
    as they were. */
export function dropCachedTitle(titleId: string): () => void {
  const before: Array<[string, string]> = []
  const without = (all: Record<string, Title[]>) => Object.fromEntries(Object.entries(all).map(([id, items]) => [id, items.filter((t) => t.id !== titleId)]))
  for (const key of storedKeys(APP_KEYS.homeCopyPrefix)) {
    const k = homeCopyKey(key.slice(APP_KEYS.homeCopyPrefix.length))
    const copy = readStored(k)
    if (!copy) continue
    const next = { ...copy, fixed: without(copy.fixed), deferred: without(copy.deferred) }
    if (JSON.stringify(next) === JSON.stringify(copy)) continue
    before.push([key, readRaw(key)!])
    writeStored(k, next)
  }
  return () => {
    for (const [key, value] of before) writeRaw(key, value)
  }
}
