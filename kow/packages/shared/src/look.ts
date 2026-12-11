import { applyReducedMotion, watchSystemMotion } from './motion/reducedMotion'
import { defineKey, readStored, subscribeStored, useStored, writeStored } from './storage'
import { STORAGE_KEYS } from './storageKeys'

/** How kownip looks in this browser: the theme, reduce transparency and reduce motion. Kept in this browser, never sent to moss. */
export type ThemeId = 'glass'
/** A switch that can follow the device's own setting. `on` and `off` override the device. */
export type SystemSwitch = 'system' | 'on' | 'off'
export interface Look { theme: ThemeId; reduceTransparency: SystemSwitch; reduceMotion: SystemSwitch }
export const DEFAULT_LOOK: Look = { theme: 'glass', reduceTransparency: 'system', reduceMotion: 'system' }

const isTheme = (value: unknown): value is ThemeId => value === 'glass'
const isSwitch = (value: unknown): value is SystemSwitch =>
  value === 'system' || value === 'on' || value === 'off'

/** Field by field: anything invalid is replaced by its default. */
function parseLook(raw: unknown): Look {
  const stored = (typeof raw === 'object' && raw !== null ? raw : {}) as Record<string, unknown>
  return {
    theme: isTheme(stored.theme) ? stored.theme : DEFAULT_LOOK.theme,
    reduceTransparency: isSwitch(stored.reduceTransparency) ? stored.reduceTransparency : DEFAULT_LOOK.reduceTransparency,
    reduceMotion: isSwitch(stored.reduceMotion) ? stored.reduceMotion : DEFAULT_LOOK.reduceMotion,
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

/** Put the look on `<html>`: the theme attribute, the reduce-transparency switch and reduced motion. */
export function applyLook(look: Look = getLook()): void {
  const root = document.documentElement
  root.setAttribute('data-theme', look.theme)
  if (look.reduceTransparency === 'system') root.removeAttribute('data-reduce-transparency')
  else root.setAttribute('data-reduce-transparency', look.reduceTransparency)
  applyReducedMotion(look.reduceMotion)
}

/** Applies the saved look before the first render, so there is no flash, and again when another tab or the device's motion setting
    changes it. */
export function installLook() {
  applyLook()
  subscribeStored(LOOK, () => applyLook())
  watchSystemMotion(() => applyLook())
}

/** The look, and the setter. Re-renders when it changes in this tab or another. */
export function useLook(): readonly [Look, typeof setLook] {
  const [look] = useStored(LOOK)
  return [look, setLook]
}
