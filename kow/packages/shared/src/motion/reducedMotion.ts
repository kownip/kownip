/** Reduced motion: no slides or zooms, only quick fades. One attribute on `<html>` says so, for CSS and for scripts.
    `applyLook` (look.ts) sets it. This file is the only one that names the device setting's media query. */
const ATTRIBUTE = 'data-reduced-motion'
const SYSTEM = '(prefers-reduced-motion: reduce)'

/** True when motion is reduced now. Ask at the time of each movement: the answer changes while the app runs. */
export const reducedMotion = (): boolean => document.documentElement.hasAttribute(ATTRIBUTE)

/** The `behavior` of a scroll that a script starts. */
export const scrollBehavior = (): 'smooth' | 'instant' => (reducedMotion() ? 'instant' : 'smooth')

/** Sets the attribute from the preference; `system` takes the device's answer. */
export function applyReducedMotion(preference: 'system' | 'on' | 'off'): void {
  const on = preference === 'system' ? (window.matchMedia?.(SYSTEM).matches ?? false) : preference === 'on'
  document.documentElement.toggleAttribute(ATTRIBUTE, on)
}

/** Calls `changed` when the device's setting changes. */
export function watchSystemMotion(changed: () => void): void {
  window.matchMedia?.(SYSTEM).addEventListener('change', changed)
}

/** Calls `changed` when the answer of `reducedMotion` changes. Returns a function that stops it. */
export function watchReducedMotion(changed: () => void): () => void {
  const watch = new MutationObserver(changed)
  watch.observe(document.documentElement, { attributeFilter: [ATTRIBUTE] })
  return () => watch.disconnect()
}
