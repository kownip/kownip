import type { Title } from './model'

// Keep a small number of shelf requests in flight; visible work jumps ahead of queued prefetches.
type Job = { key: string; priority: number; run: () => Promise<unknown>; resolve: (value: unknown) => void; reject: (error: unknown) => void }
const queue: Job[] = []
let running = 0
const MAX_REQUESTS = 4

function drain() {
  while (running < MAX_REQUESTS && queue.length) {
    queue.sort((a, b) => b.priority - a.priority)
    const job = queue.shift()!
    running++
    void job.run().then(job.resolve, job.reject).finally(() => { running--; drain() })
  }
}

export function scheduleRow<T>(key: string, visible: boolean, run: () => Promise<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    queue.push({ key, priority: visible ? 1 : 0, run, resolve: (value) => resolve(value as T), reject })
    drain()
  })
}

export function prioritizeRow(key: string, visible: boolean) {
  for (const job of queue) if (job.key === key) job.priority = visible ? 1 : 0
}

type CachedRow = { updated: number; items: Title[] }
type Store = Record<string, CachedRow>
const MAX_ROWS = 24
const MAX_BYTES = 256 * 1024
const MAX_AGE = 24 * 60 * 60 * 1000

function readStore(key: string): Store {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(key) ?? '{}')
    if (!value || typeof value !== 'object' || Array.isArray(value)) return {}
    return Object.fromEntries(Object.entries(value).filter(([, entry]) =>
      entry && typeof entry === 'object' && typeof entry.updated === 'number' && Date.now() - entry.updated < MAX_AGE && Array.isArray(entry.items))) as Store
  } catch { return {} }
}

export function readCachedRow(storageKey: string, rowKey: string): CachedRow | undefined {
  return readStore(storageKey)[rowKey]
}

export function cacheRow(storageKey: string, rowKey: string, items: Title[]) {
  try {
    const store = readStore(storageKey)
    store[rowKey] = { updated: Date.now(), items }
    const entries = Object.entries(store).sort((a, b) => Number(b[0].startsWith('fixed:')) - Number(a[0].startsWith('fixed:')) || b[1].updated - a[1].updated).slice(0, MAX_ROWS)
    let encoded = JSON.stringify(Object.fromEntries(entries))
    while (encoded.length * 2 > MAX_BYTES && entries.length > 1) {
      entries.pop()
      encoded = JSON.stringify(Object.fromEntries(entries))
    }
    if (encoded.length * 2 <= MAX_BYTES) localStorage.setItem(storageKey, encoded)
  } catch { /* Storage is optional or may be full. */ }
}

/** The start of every Home row cache key in localStorage (one key per server and user). */
export const ROW_STORE_PREFIX = 'kow.home.rows.v1:'

/** Drops the title from every stored Home row, for every server and user. Returns a function that puts the stored rows
    back as they were. */
export function dropCachedTitle(titleId: string): () => void {
  const before: Array<[string, string]> = []
  try {
    for (const key of Object.keys(localStorage)) {
      if (!key.startsWith(ROW_STORE_PREFIX)) continue
      const store = readStore(key)
      let changed = false
      for (const row of Object.values(store)) {
        const items = row.items.filter((t) => t?.id !== titleId)
        if (items.length !== row.items.length) { row.items = items; changed = true }
      }
      if (!changed) continue
      before.push([key, localStorage.getItem(key)!])
      localStorage.setItem(key, JSON.stringify(store))
    }
  } catch { /* Storage is optional. */ }
  return () => {
    try { for (const [key, value] of before) localStorage.setItem(key, value) } catch { /* Storage is optional. */ }
  }
}
