/** Keyboard navigation stays active until a pointer press explicitly returns control to the pointer. */
export function installInputModality() {
  const root = document.documentElement
  const set = (keyboard: boolean) => {
    if (keyboard === (root.dataset.inputMode === 'keyboard')) return
    if (keyboard) root.dataset.inputMode = 'keyboard'
    else delete root.dataset.inputMode
    document.dispatchEvent(new CustomEvent('kow:input-mode', { detail: keyboard ? 'keyboard' : 'pointer' }))
  }
  const key = (event: KeyboardEvent) => {
    if (!event.metaKey && !event.ctrlKey && !event.altKey) set(true)
  }
  const down = () => set(false)
  document.addEventListener('keydown', key, true)
  document.addEventListener('pointerdown', down, true)
  return () => {
    document.removeEventListener('keydown', key, true)
    document.removeEventListener('pointerdown', down, true)
    delete root.dataset.inputMode
  }
}

export const isKeyboardInput = () => document.documentElement.dataset.inputMode === 'keyboard'
