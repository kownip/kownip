import { useEffect, useSyncExternalStore, type CSSProperties, type RefObject } from 'react'
import { reducedMotion, watchReducedMotion } from '@kow/shared'

/** Lets the widgets of edit mode wiggle (Dashboard.css) while `on`. Only a widget on the screen gets `data-wiggle`, and
    without it the movement is paused. A hidden tab needs nothing: the browser runs no animation there. */
export function useWiggle(grid: RefObject<HTMLElement | null>, on: boolean, keys: string) {
  const calm = useSyncExternalStore(watchReducedMotion, reducedMotion)
  useEffect(() => {
    const box = grid.current
    if (!box || !on || calm || typeof IntersectionObserver === 'undefined') return
    const cells = [...box.children]
    const seen = new IntersectionObserver((entries) => {
      for (const { target, isIntersecting } of entries) target.toggleAttribute('data-wiggle', isIntersecting)
    })
    for (const cell of cells) seen.observe(cell)
    return () => {
      seen.disconnect()
      for (const cell of cells) cell.removeAttribute('data-wiggle')
    }
  }, [grid, on, calm, keys])
}

/** The phase (0 to 1) and the pace (0.85 to 1.15) of a widget's wiggle. They come from its key, so it keeps them when it
    moves, and no two neighbours swing together. */
export function swingOf(key: string): CSSProperties {
  let hash = 0
  for (const letter of key) hash = (hash * 31 + letter.charCodeAt(0)) % 9973
  return { '--swing-phase': (hash % 97) / 97, '--swing-pace': 0.85 + (hash % 31) / 100 } as CSSProperties
}
