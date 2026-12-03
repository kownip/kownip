/** Safari does not shrink the layout viewport for the on-screen keyboard (and ignores `interactive-widget`), so
 *  sticky and fixed bottoms stay behind it. This measures the visual viewport and publishes the keyboard height as
 *  `--keyboard-inset` and `data-keyboard` on <html>. Returns a function that undoes it. */
export function installKeyboardInset(): () => void {
  const vv = window.visualViewport
  if (!vv) return () => {}
  const root = document.documentElement
  const clear = () => {
    root.style.removeProperty('--keyboard-inset')
    root.removeAttribute('data-keyboard')
  }
  const update = () => {
    const inset = Math.max(0, Math.round(window.innerHeight - vv.height - vv.offsetTop))
    // A gap of 80px or less is toolbar movement or pinch rounding, not a keyboard.
    if (inset > 80) {
      root.style.setProperty('--keyboard-inset', `${inset}px`)
      root.setAttribute('data-keyboard', '')
    } else clear()
  }
  update()
  vv.addEventListener('resize', update)
  vv.addEventListener('scroll', update)
  return () => {
    vv.removeEventListener('resize', update)
    vv.removeEventListener('scroll', update)
    clear()
  }
}
