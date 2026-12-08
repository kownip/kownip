/** Stops the click that the browser sends at the end of a drag on `el`: it is the drag's own, not a press on what is
    under the finger. Call it when the drag ends. That click comes in the same task, so a drag with no click does not stop
    a later one. Returns a cancel function. */
export function swallowNextClick(el: HTMLElement): () => void {
  const click = (event: MouseEvent) => { event.preventDefault(); event.stopPropagation() }
  el.addEventListener('click', click, { once: true, capture: true })
  const cancel = () => {
    el.removeEventListener('click', click, { capture: true })
    window.clearTimeout(timer)
  }
  const timer = window.setTimeout(cancel, 0)
  return cancel
}
