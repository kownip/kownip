import { defineKey, readStored, subscribeStored, useStored, writeStored } from './storage'
import { STORAGE_KEYS } from './storageKeys'

/** How kownip looks in this browser: the theme and reduce transparency. Kept in this browser, never sent to moss. */
export type ThemeId = 'glass'
export type ReduceTransparency = 'system' | 'on' | 'off'
export interface Look { theme: ThemeId; reduceTransparency: ReduceTransparency }
export const DEFAULT_LOOK: Look = { theme: 'glass', reduceTransparency: 'system' }

const isTheme = (value: unknown): value is ThemeId => value === 'glass'
const isTransparency = (value: unknown): value is ReduceTransparency =>
  value === 'system' || value === 'on' || value === 'off'

/** Field by field: anything invalid is replaced by its default. */
function parseLook(raw: unknown): Look {
  const stored = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>
  return {
    theme: isTheme(stored.theme) ? stored.theme : DEFAULT_LOOK.theme,
    reduceTransparency: isTransparency(stored.reduceTransparency) ? stored.reduceTransparency : DEFAULT_LOOK.reduceTransparency,
  }
}

export const LOOK = defineKey<Look>(STORAGE_KEYS.look, DEFAULT_LOOK, parseLook)

/** The current look. The same object until something changes. */
export const getLook = (): Look => readStored(LOOK)

/** Change the look: saved to this browser and applied. A blocked store never throws. */
export function setLook(patch: Partial<Look>): void {
  writeStored(LOOK, { ...getLook(), ...patch })
  applyLook()
}

/** Put the look on `<html>`: the theme attribute and the reduce-transparency switch. */
export function applyLook(look: Look = getLook()): void {
  const root = document.documentElement
  root.setAttribute('data-theme', look.theme)
  if (look.reduceTransparency === 'system') root.removeAttribute('data-reduce-transparency')
  else root.setAttribute('data-reduce-transparency', look.reduceTransparency)
}

/** Applies the saved look before the first render, so there is no flash, and again when another tab changes it. */
export function installLook() {
  applyLook()
  subscribeStored(LOOK, () => applyLook())
}

/** The look, and the setter. Re-renders when it changes in this tab or another. */
export function useLook(): readonly [Look, typeof setLook] {
  const [look] = useStored(LOOK)
  return [look, setLook]
}
