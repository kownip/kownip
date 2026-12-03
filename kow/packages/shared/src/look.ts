import { useSyncExternalStore } from 'react'

/** How kownip looks in this browser: the theme and reduce transparency. Kept in this browser, never sent to moss. */
export const LOOK_KEY = 'kow-look'
export type ThemeId = 'glass'
export type ReduceTransparency = 'system' | 'on' | 'off'
export interface Look { theme: ThemeId; reduceTransparency: ReduceTransparency }
export const DEFAULT_LOOK: Look = { theme: 'glass', reduceTransparency: 'system' }

const isTheme = (value: unknown): value is ThemeId => value === 'glass'
const isTransparency = (value: unknown): value is ReduceTransparency =>
  value === 'system' || value === 'on' || value === 'off'

/** What is stored, field by field, with anything invalid replaced by its default. */
export function readLook(): Look {
  const look = { ...DEFAULT_LOOK }
  try {
    const raw = localStorage.getItem(LOOK_KEY)
    if (!raw) return look
    const stored = JSON.parse(raw) as Record<string, unknown>
    if (isTheme(stored.theme)) look.theme = stored.theme
    if (isTransparency(stored.reduceTransparency)) look.reduceTransparency = stored.reduceTransparency
  } catch {
    return { ...DEFAULT_LOOK }
  }
  return look
}

let snapshot: Look | undefined
const listeners = new Set<() => void>()

/** The current look. The same object until something changes. */
export function getLook(): Look {
  snapshot ??= readLook()
  return snapshot
}

/** Read storage again, apply it to the document, and tell every subscriber. */
export function reloadLook(): void {
  snapshot = readLook()
  applyLook(snapshot)
  listeners.forEach((listener) => listener())
}

/** Change the look: saved to this browser, applied, and announced. A blocked store never throws. */
export function setLook(patch: Partial<Look>): void {
  snapshot = { ...getLook(), ...patch }
  try {
    localStorage.setItem(LOOK_KEY, JSON.stringify(snapshot))
  } catch {
    // A full or blocked storage must not break the page; the change still applies for this visit.
  }
  applyLook(snapshot)
  listeners.forEach((listener) => listener())
}

/** Put the look on `<html>`: the theme attribute and the reduce-transparency switch. */
export function applyLook(look: Look = getLook()): void {
  const root = document.documentElement
  root.setAttribute('data-theme', look.theme)
  if (look.reduceTransparency === 'system') root.removeAttribute('data-reduce-transparency')
  else root.setAttribute('data-reduce-transparency', look.reduceTransparency)
}

/** Applies the saved look before the first render, so there is no flash. */
export function installLook() {
  applyLook(getLook())
}

const subscribe = (listener: () => void) => {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

/** The look, and the setter. Re-renders when it changes in this tab or another. */
export function useLook(): readonly [Look, typeof setLook] {
  const look = useSyncExternalStore(subscribe, getLook)
  return [look, setLook]
}

if (typeof window !== 'undefined') {
  window.addEventListener('storage', (event) => {
    if (event.key === LOOK_KEY || event.key === null) reloadLook()
  })
}
