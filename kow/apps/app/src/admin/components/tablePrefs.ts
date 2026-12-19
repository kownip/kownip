/* Column widths and hidden columns for a DataTable, one JSON object per table. The small
   TablePrefsStore interface is the seam: a later moss-backed settings source can replace
   localStorageTablePrefs without touching DataTable. Reads are defensive, so bad JSON, an old
   version, absurd widths or a column this table no longer has cannot break rendering. */

import { useEffect, useRef, useState } from 'react'
import { defineKey, readStored, writeStored } from '@kow/shared'
import type { SavedWidth } from './columnWidths'

export const TABLE_PREFS_VERSION = 1
const MIN_WIDTH = 24
const MAX_WIDTH = 2000
const MAX_ROOM = 20_000

export interface TablePrefs {
  v: typeof TABLE_PREFS_VERSION
  hidden: string[]
  widths: Record<string, number>
  /** How wide the table's box was when each width was made, by column id. A width saved before this was kept has none. */
  rooms: Record<string, number>
}

export interface TablePrefsStore {
  read(): TablePrefs | null
  write(prefs: TablePrefs): void
}

const empty = (hidden: readonly string[] = []): TablePrefs => ({ v: 1, hidden: [...hidden], widths: {}, rooms: {} })

/** The px values of a stored record that make sense; the rest are dropped. */
function numbers(value: unknown, max: number): Record<string, number> {
  if (typeof value !== 'object' || value === null) return {}
  return Object.fromEntries(Object.entries(value as Record<string, unknown>).flatMap(([id, px]) => (
    typeof px === 'number' && Number.isFinite(px) && px >= MIN_WIDTH && px <= max ? [[id, Math.round(px)]] : [])))
}

/** Keep only what this table can use; anything else falls back to the defaults. */
function clean(value: unknown): TablePrefs | null {
  if (typeof value !== 'object' || value === null) return null
  const raw = value as Record<string, unknown>
  if (raw.v !== TABLE_PREFS_VERSION) return null
  const hidden = Array.isArray(raw.hidden)
    ? raw.hidden.filter((id): id is string => typeof id === 'string' && id !== '')
    : []
  const widths = numbers(raw.widths, MAX_WIDTH)
  const rooms = numbers(raw.rooms, MAX_ROOM)
  return { v: TABLE_PREFS_VERSION, hidden: [...new Set(hidden)], widths, rooms }
}

/** The default store: one localStorage key per table. */
export function localStorageTablePrefs(key: string): TablePrefsStore {
  const stored = defineKey<TablePrefs | null>(key, null, clean)
  return {
    read: () => readStored(stored),
    write: (prefs) => writeStored(stored, prefs),
  }
}

export interface TablePrefsController {
  isHidden(id: string): boolean
  toggle(id: string): void
  showAll(): void
  widthOf(id: string): SavedWidth | undefined
  /** `room` is how wide the table's box is now. */
  setWidth(id: string, width: number, room: number): void
  resetWidth(id: string): void
}

/**
 * The page owns the instance and passes the controller to DataTable, so the same settings can
 * drive the table and its menu. `defaultHidden` is materialised on the first change, which keeps
 * a stored choice authoritative afterwards.
 */
export function useTablePrefs(
  store: TablePrefsStore,
  defaultHidden: readonly string[] = [],
): TablePrefsController {
  const [stored, setStored] = useState<TablePrefs | null>(() => store.read())
  const current = stored ?? empty(defaultHidden)
  const dirty = useRef(false)

  // Write after the commit, so several synchronous toggles compose into one stored object.
  useEffect(() => {
    if (!dirty.current || stored === null) return
    dirty.current = false
    store.write(stored)
  }, [stored, store])

  const update = (change: (current: TablePrefs) => TablePrefs) => {
    dirty.current = true
    setStored((previous) => change(previous ?? empty(defaultHidden)))
  }

  return {
    isHidden: (id) => current.hidden.includes(id),
    toggle: (id) => update((previous) => {
      const hidden = new Set(previous.hidden)
      if (hidden.has(id)) hidden.delete(id)
      else hidden.add(id)
      return { ...previous, hidden: [...hidden] }
    }),
    showAll: () => update((previous) => ({ ...previous, hidden: [] })),
    widthOf: (id) => {
      const width = current.widths[id]
      return width === undefined ? undefined : { width, room: current.rooms[id] }
    },
    setWidth: (id, width, room) => {
      if (!Number.isFinite(width)) return
      const value = Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, Math.round(width)))
      update((previous) => ({ ...previous, widths: { ...previous.widths, [id]: value }, rooms: { ...previous.rooms, [id]: Math.round(room) } }))
    },
    resetWidth: (id) => update((previous) => {
      const [widths, rooms] = [{ ...previous.widths }, { ...previous.rooms }]
      delete widths[id]
      delete rooms[id]
      return { ...previous, widths, rooms }
    }),
  }
}
