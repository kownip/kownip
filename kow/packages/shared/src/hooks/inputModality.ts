/** Only keys that move focus start keyboard mode. Esc, Enter, typing and the like must not: closing a dialog with Esc
 * hands focus back to its trigger by script, and that must not draw a ring. Tab stays so a Tab-only user sees where focus is. */
const NAVIGATION_KEYS = new Set(['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Tab'])

/** Pointer presses or sustained mouse movement return control to the pointer. */
export function installInputModality() {
  const root = document.documentElement
  const set = (keyboard: boolean) => {
    if (keyboard === (root.dataset.inputMode === 'keyboard')) return
    if (keyboard) root.dataset.inputMode = 'keyboard'
    else delete root.dataset.inputMode
    document.dispatchEvent(new CustomEvent('kow:input-mode', { detail: keyboard ? 'keyboard' : 'pointer' }))
  }
  let movement: { started: number; last: number; x: number; y: number } | undefined
  const key = (event: KeyboardEvent) => {
    if (!NAVIGATION_KEYS.has(event.key) || event.metaKey || event.ctrlKey || event.altKey) return
    movement = undefined
    set(true)
  }
  const down = () => { movement = undefined; set(false) }
  const move = (event: PointerEvent) => {
    if (event.pointerType !== 'mouse' || !isKeyboardInput()) return
    const now = Date.now()
    if (movement && event.clientX === movement.x && event.clientY === movement.y) return
    if (!movement || now - movement.last > 1000) {
      movement = { started: now, last: now, x: event.clientX, y: event.clientY }
      return
    }
    movement.last = now
    movement.x = event.clientX
    movement.y = event.clientY
    if (now - movement.started >= 250) {
      movement = undefined
      set(false)
      document.dispatchEvent(new Event('kow:mouse-navigation'))
    }
  }
  document.addEventListener('keydown', key, true)
  document.addEventListener('pointerdown', down, true)
  document.addEventListener('pointermove', move, true)
  return () => {
    document.removeEventListener('keydown', key, true)
    document.removeEventListener('pointerdown', down, true)
    document.removeEventListener('pointermove', move, true)
    delete root.dataset.inputMode
  }
}

export const isKeyboardInput = () => document.documentElement.dataset.inputMode === 'keyboard'

/** True when focus is a keyboard ring: keyboard mode and the browser agrees. Script focus after a click is not. */
export const isKeyboardFocus = (el: Element) => isKeyboardInput() && el.matches(':focus-visible')
