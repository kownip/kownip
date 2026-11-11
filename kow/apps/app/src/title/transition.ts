import { flushSync } from 'react-dom'
import type { NavigateFunction } from 'react-router'

/** The view-transition name the clicked card and the title page's hero share, so the card grows into the hero. */
export const TITLE_ART = 'title-art'

/** Which card a title was opened from: its shelf and id, because one title can sit in several shelves. */
export interface Origin { shelf: string; id: string }

let opened: Origin | null = null
let returning: Origin | null = null
let focusOrigin: Origin | null = null

/** Remember the source card before navigation away from Home. */
export function rememberCardFocus(origin: Origin) { focusOrigin = origin }

/** Consume the source card once Home has rendered it, including after browser Back. */
export function restoreCardFocus(shelf: string, id: string) {
  if (focusOrigin?.shelf !== shelf || focusOrigin.id !== id) return false
  focusOrigin = null
  return true
}

/** The name for the card at `origin`, only while Back is carrying the hero home; Home asks as it renders. */
export function returnName(shelf: string, id: string) {
  return returning && returning.shelf === shelf && returning.id === id ? TITLE_ART : undefined
}

/** react-router's own `viewTransition` option is not available in a hash router, so these call the browser API.
    The router commits synchronously (`useTransitions={false}`) so the new page is in the DOM when the browser takes
    its "after" snapshot. Without the API they just navigate. */
const canMorph = () => 'startViewTransition' in document
/** How long a click may wait for `ready` before the page opens as it is. */
const READY_MS = 600
const inTransition = (go: () => void, ready?: Promise<unknown>) => {
  const run = () => flushSync(go)
  if (!canMorph()) { run(); return undefined }
  // The browser keeps showing the old page until this promise settles, then snapshots the new one.
  return document.startViewTransition(ready ? () => Promise.race([ready, new Promise((r) => setTimeout(r, READY_MS))]).then(run) : run)
}

/** Open a title from a card using either a picture morph or a page fade. `ready` holds navigation back (up to
    READY_MS) until the page's data and picture are in hand, so the transition arrives on the finished page. */
export function openTitle(navigate: NavigateFunction, card: HTMLElement, to: string, origin: Origin, ready?: Promise<unknown>, mode: 'morph' | 'fade' = 'morph') {
  rememberCardFocus(origin)
  opened = mode === 'morph' ? origin : null
  const art = card.querySelector<HTMLElement>('.hm-art')
  // Two elements with one name abort the whole transition. Back leaves its name on a card until Home next renders, so clear any other.
  document.querySelectorAll<HTMLElement>('.hm-art').forEach((el) => { if (el !== art) el.style.viewTransitionName = '' })
  if (art && canMorph()) art.style.viewTransitionName = mode === 'morph' ? TITLE_ART : ''
  const t = inTransition(() => navigate(to), ready)
  // Opening and going back style the pictures differently (see styles.css).
  if (t && mode === 'morph') {
    document.documentElement.setAttribute('data-opening', '')
    void t.finished.finally(() => document.documentElement.removeAttribute('data-opening'))
  }
}

/** Back from a title page: the hero shrinks into the card it grew from, if the page was opened from one. Home reads
    `returnName` as it renders, scrolls that card into view, and the browser morphs the hero into it. */
export function closeTitle(navigate: NavigateFunction) {
  const to = () => (history.length > 1 ? navigate(-1) : navigate('/'))
  if (!opened) { inTransition(to); return } // no card to shrink into: still a transition, a fade, not a bare swap
  returning = opened
  opened = null
  const t = inTransition(to)
  void t?.finished.finally(() => { returning = null })
  if (!t) returning = null
}

/** The title page was reached by a card growing into it: its hero must already be on screen when the browser takes
    the "after" snapshot (no fade-in from nothing). While the title loads it wears no picture: the card's poster
    would show as a giant crop of itself. */
export const arrivedByCard = () => opened !== null
