import { useSyncExternalStore } from 'react'

/** KOW's own preferences: per browser, never sent to moss. */
export const PREFS_KEY = 'kow.prefs'
export type ThemeId = 'glass'
export type ReduceTransparency = 'system' | 'on' | 'off'
/** Seconds between refreshes of the lists KOW polls; 0 is off. */
export type RefreshSeconds = 0 | 5 | 15 | 60
export interface Prefs { theme: ThemeId; reduceTransparency: ReduceTransparency; refreshSeconds: RefreshSeconds }
export const DEFAULT_PREFS: Prefs = { theme: 'glass', reduceTransparency: 'system', refreshSeconds: 5 }

const isTheme = (value: unknown): value is ThemeId => value === 'glass'
const isTransparency = (value: unknown): value is ReduceTransparency =>
  value === 'system' || value === 'on' || value === 'off'
const isRefresh = (value: unknown): value is RefreshSeconds =>
  value === 0 || value === 5 || value === 15 || value === 60

/** What is stored, field by field, with anything invalid replaced by its default. */
export function readPrefs(): Prefs {
  const prefs = { ...DEFAULT_PREFS }
  try {
    const raw = localStorage.getItem(PREFS_KEY)
    if (!raw) return prefs
    const stored = JSON.parse(raw) as Record<string, unknown>
    if (isTheme(stored.theme)) prefs.theme = stored.theme
    if (isTransparency(stored.reduceTransparency)) prefs.reduceTransparency = stored.reduceTransparency
    if (isRefresh(stored.refreshSeconds)) prefs.refreshSeconds = stored.refreshSeconds
  } catch {
    return { ...DEFAULT_PREFS }
  }
  return prefs
}

let snapshot: Prefs | undefined
const listeners = new Set<() => void>()

/** The current preferences. The same object until something changes. */
export function getPrefs(): Prefs {
  snapshot ??= readPrefs()
  return snapshot
}

/** Read storage again, apply it to the document, and tell every subscriber. */
export function reloadPrefs(): void {
  snapshot = readPrefs()
  applyPrefs(snapshot)
  listeners.forEach((listener) => listener())
}

/** Change some preferences: saved to this browser, applied, and announced. A blocked store never throws. */
export function setPrefs(patch: Partial<Prefs>): void {
  snapshot = { ...getPrefs(), ...patch }
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify(snapshot))
  } catch {
    // A full or blocked storage must not break the page; the change still applies for this visit.
  }
  applyPrefs(snapshot)
  listeners.forEach((listener) => listener())
}

/** Put the preferences on `<html>`: the theme attribute and the reduce-transparency switch. */
export function applyPrefs(prefs: Prefs = getPrefs()): void {
  const root = document.documentElement
  root.setAttribute('data-theme', prefs.theme)
  if (prefs.reduceTransparency === 'system') root.removeAttribute('data-reduce-transparency')
  else root.setAttribute('data-reduce-transparency', prefs.reduceTransparency)
}

const subscribe = (listener: () => void) => {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

/** The preferences, and the setter. Re-renders when they change in this tab or another. */
export function usePrefs(): readonly [Prefs, typeof setPrefs] {
  const prefs = useSyncExternalStore(subscribe, getPrefs)
  return [prefs, setPrefs]
}

/** How often the lists and the dashboard refetch, or `false` when the person turned refresh off. */
export function useRefreshInterval(): number | false {
  const [prefs] = usePrefs()
  return prefs.refreshSeconds === 0 ? false : prefs.refreshSeconds * 1000
}

if (typeof window !== 'undefined') {
  window.addEventListener('storage', (event) => {
    if (event.key === PREFS_KEY || event.key === null) reloadPrefs()
  })
}
