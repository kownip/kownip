import { flushSync } from 'react-dom'
import type { NavigateFunction } from 'react-router'

/** The view-transition name the clicked card and the title page's hero share, so the card grows into the hero. */
export const TITLE_ART = 'title-art'

/** Which card a title was opened from: its shelf and id, because one title can sit in several shelves. */
export interface Origin { shelf: string; id: string }

let opened: Origin | null = null
let openedArt: string | undefined
let returning: Origin | null = null

/** The name for the card at `origin`, only while Back is carrying the hero home; Home asks as it renders. */
export function returnName(shelf: string, id: string) {
  return returning && returning.shelf === shelf && returning.id === id ? TITLE_ART : undefined
}

/** react-router's own `viewTransition` option is not available in a hash router, so these call the browser API.
    The router commits synchronously (`useTransitions={false}`) so the new page is in the DOM when the browser takes
    its "after" snapshot. Without the API they just navigate. */
const canMorph = () => 'startViewTransition' in document
const inTransition = (go: () => void) => {
  const run = () => flushSync(go)
  if (!canMorph()) { run(); return undefined }
  return document.startViewTransition(run)
}

/** Open a title from a card: name the card's picture for the browser's snapshot, then navigate inside a view
    transition. Home unmounts on the way, so the name never outlives the click. */
export function openTitle(navigate: NavigateFunction, card: HTMLElement, to: string, origin: Origin) {
  opened = origin
  const art = card.querySelector<HTMLElement>('.hm-art')
  openedArt = art?.style.background || undefined
  if (art && canMorph()) art.style.viewTransitionName = TITLE_ART
  inTransition(() => navigate(to))
}

/** Back from a title page: the hero shrinks into the card it grew from, if the page was opened from one. Home reads
    `returnName` as it renders, scrolls that card into view, and the browser morphs the hero into it. */
export function closeTitle(navigate: NavigateFunction) {
  const to = () => (history.length > 1 ? navigate(-1) : navigate('/'))
  if (!opened) { to(); return }
  returning = opened
  opened = null
  const t = inTransition(to)
  void t?.finished.finally(() => { returning = null })
  if (!t) returning = null
}

/** The title page was reached by a card growing into it: its hero must already be on screen when the browser takes
    the "after" snapshot (no fade-in from nothing), and while the title loads it wears the card's own picture. */
export const arrivedByCard = () => opened !== null
export const cardArt = () => openedArt
