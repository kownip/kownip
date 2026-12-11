/** How long past the computed end to wait for a `transitionend` that does not come. */
const MARGIN_MS = 50

const ms = (time: string) => parseFloat(time) * (time.trim().endsWith('ms') ? 1 : 1000) || 0
const list = (value: string) => value.split(',').map((v) => v.trim())

/** The time `property` takes to change on `el`, with its delay (ms); 0 when it does not animate. */
function transitionMs(el: HTMLElement, property: string): number {
  const style = getComputedStyle(el)
  const durations = list(style.transitionDuration)
  const delays = list(style.transitionDelay)
  // CSS repeats a shorter list of times to match the properties.
  return Math.max(0, ...list(style.transitionProperty).map((name, i) => {
    const duration = ms(durations[i % durations.length]!)
    return duration > 0 && (name === property || name === 'all') ? duration + ms(delays[i % delays.length]!) : 0
  }))
}

/** Calls `done` once: when `property` ends its transition on `el`, or after the element's own computed
    transition duration plus a margin, whichever is first. With no transition, or under reduced motion, it calls `done`
    in a microtask. Call it after the change that starts the transition. Returns a cancel function. */
export function afterTransition(el: HTMLElement, property: string, done: () => void): () => void {
  let timer: number | undefined
  let over = false
  const cancel = () => {
    over = true
    el.removeEventListener('transitionend', onEnd)
    window.clearTimeout(timer)
  }
  const finish = () => {
    if (over) return
    cancel()
    done()
  }
  // A child's transition bubbles up to here too.
  const onEnd = (event: TransitionEvent) => { if (event.target === el && event.propertyName === property) finish() }
  const reduced = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches ?? false
  const duration = reduced ? 0 : transitionMs(el, property)
  if (duration > 0) {
    el.addEventListener('transitionend', onEnd)
    timer = window.setTimeout(finish, duration + MARGIN_MS)
  } else queueMicrotask(finish)
  return cancel
}
