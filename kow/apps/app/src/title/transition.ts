import { flushSync } from 'react-dom'
import type { NavigateFunction } from 'react-router'

/** The view-transition name the clicked card and the title page's hero share, so the card grows into the hero. */
export const TITLE_ART = 'title-art'

/** Which card a title was opened from: its shelf and id, because one title can sit in several shelves. */
export interface Origin { shelf: string; id: string }

let opened: Origin | null = null
let focusOrigin: Origin | null = null

/** Remember the source card before navigation away from Home. */
export function rememberCardFocus(origin: Origin) { focusOrigin = origin }
export function pendingCardShelf() { return focusOrigin?.shelf }

/** Consume the source card once Home has rendered it, including after browser Back. */
export function restoreCardFocus(shelf: string, id: string) {
  if (focusOrigin?.shelf !== shelf || focusOrigin.id !== id) return false
  focusOrigin = null
  return true
}

/** react-router's own `viewTransition` option is not available in a hash router, so these call the browser API.
    The router commits synchronously (`useTransitions={false}`) so the new page is in the DOM when the browser takes
    its "after" snapshot. Without the API they just navigate. */
const canMorph = () => 'startViewTransition' in document && !window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
/** How long a click may wait for `ready` before the page opens as it is. */
const READY_MS = 600
const inTransition = (go: () => void, ready?: Promise<unknown>) => {
  const run = () => flushSync(go)
  if (!canMorph()) { run(); return undefined }
  // The browser keeps showing the old page until this promise settles, then snapshots the new one.
  return document.startViewTransition(ready ? () => Promise.race([ready, new Promise((r) => setTimeout(r, READY_MS))]).then(run) : run)
}

let heroFold: ReturnType<typeof inTransition>

function finishHeroFold() {
  heroFold = undefined
  document.documentElement.removeAttribute('data-title-folding')
}

/** Reflow the real page in one commit while the browser moves the hero and episode snapshots. */
export function toggleTitleHero(go: () => void, animate: boolean) {
  heroFold?.skipTransition()
  if (!animate || !canMorph()) { finishHeroFold(); go(); return }

  document.documentElement.setAttribute('data-title-folding', '')
  const transition = inTransition(go)
  heroFold = transition
  const finish = () => { if (heroFold === transition) finishHeroFold() }
  void transition?.finished.then(finish, finish)
}

/** Open a title from a card using either a picture morph or a page fade. `ready` holds navigation back (up to
    READY_MS) until the page's data and picture are in hand, so the transition arrives on the finished page. */
export function openTitle(navigate: NavigateFunction, card: HTMLElement, to: string, origin: Origin, ready?: Promise<unknown>, mode: 'morph' | 'fade' = 'morph') {
  rememberCardFocus(origin)
  opened = mode === 'morph' && canMorph() ? origin : null
  const art = card.querySelector<HTMLElement>('.hm-art')
  // Two elements with one name abort the whole transition, so clear any other card.
  document.querySelectorAll<HTMLElement>('.hm-art').forEach((el) => { if (el !== art) el.style.viewTransitionName = '' })
  if (art && canMorph()) art.style.viewTransitionName = mode === 'morph' ? TITLE_ART : ''
  const t = inTransition(() => navigate(to), ready)
  // Opening and going back style the pictures differently (see styles.css).
  if (t && mode === 'morph') {
    document.documentElement.setAttribute('data-opening', '')
    void t.finished.finally(() => document.documentElement.removeAttribute('data-opening'))
  }
}

/** Back from a title page: fade the whole page, including the hero, into the previous page. */
export function closeTitle(navigate: NavigateFunction) {
  if (heroFold) { heroFold.skipTransition(); finishHeroFold() }
  const to = () => (history.length > 1 ? navigate(-1) : navigate('/'))
  // Remove the hero's separate snapshot before the browser captures the outgoing page.
  document.querySelectorAll<HTMLElement>('.hero').forEach((hero) => {
    if (hero.style.viewTransitionName === TITLE_ART) hero.style.viewTransitionName = 'none'
  })
  opened = null
  inTransition(to)
}

/** The title page was reached by a card growing into it: its hero must already be on screen when the browser takes
    the "after" snapshot (no fade-in from nothing). While the title loads it wears no picture: the card's poster
    would show as a giant crop of itself. */
export const arrivedByCard = () => opened !== null
