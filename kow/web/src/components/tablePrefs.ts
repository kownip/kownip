/* Column widths and hidden columns for a DataTable, one JSON object per table. The small
   TablePrefsStore interface is the seam: a later moss-backed settings source can replace
   localStorageTablePrefs without touching DataTable. Reads are defensive, so bad JSON, an old
   version, absurd widths or a column this table no longer has cannot break rendering. */

import { useEffect, useRef, useState } from 'react'

export const TABLE_PREFS_VERSION = 1
const MIN_WIDTH = 24
const MAX_WIDTH = 2000

export interface TablePrefs {
  v: typeof TABLE_PREFS_VERSION
  hidden: string[]
  widths: Record<string, number>
}

export interface TablePrefsStore {
  read(): TablePrefs | null
  write(prefs: TablePrefs): void
}

const empty = (hidden: readonly string[] = []): TablePrefs => ({ v: 1, hidden: [...hidden], widths: {} })

/** Keep only what this table can use; anything else falls back to the defaults. */
function clean(value: unknown): TablePrefs | null {
  if (typeof value !== 'object' || value === null) return null
  const raw = value as Record<string, unknown>
  if (raw.v !== TABLE_PREFS_VERSION) return null
  const hidden = Array.isArray(raw.hidden)
    ? raw.hidden.filter((id): id is string => typeof id === 'string' && id !== '')
    : []
  const widths: Record<string, number> = {}
  if (typeof raw.widths === 'object' && raw.widths !== null) {
    for (const [id, width] of Object.entries(raw.widths as Record<string, unknown>)) {
      if (typeof width === 'number' && Number.isFinite(width) && width >= MIN_WIDTH && width <= MAX_WIDTH) {
        widths[id] = Math.round(width)
      }
    }
  }
  return { v: TABLE_PREFS_VERSION, hidden: [...new Set(hidden)], widths }
}

/** The default store: one localStorage key per table. */
export function localStorageTablePrefs(key: string): TablePrefsStore {
  return {
    read() {
      try {
        const raw = localStorage.getItem(key)
        return raw === null ? null : clean(JSON.parse(raw))
      } catch {
        return null
      }
    },
    write(prefs) {
      try {
        localStorage.setItem(key, JSON.stringify(prefs))
      } catch {
        // A full or blocked storage must not stop the table from working.
      }
    },
  }
}

export interface TablePrefsController {
  isHidden(id: string): boolean
  toggle(id: string): void
  showAll(): void
  widthOf(id: string): number | undefined
  setWidth(id: string, width: number): void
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
    widthOf: (id) => current.widths[id],
    setWidth: (id, width) => {
      if (!Number.isFinite(width)) return
      const value = Math.min(MAX_WIDTH, Math.max(MIN_WIDTH, Math.round(width)))
      update((previous) => ({ ...previous, widths: { ...previous.widths, [id]: value } }))
    },
    resetWidth: (id) => update((previous) => {
      const widths = { ...previous.widths }
      delete widths[id]
      return { ...previous, widths }
    }),
  }
}
