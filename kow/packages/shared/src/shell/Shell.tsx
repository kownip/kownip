import { Fragment, createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import { Link, NavLink, Outlet, useLocation, useNavigate } from 'react-router'
import { useMagnifier, placeOn } from '../hooks/useMagnifier'
import { usePhone } from '../hooks/usePhone'
import { Keycap, shortcutModifier } from '../components/KeyboardShortcut'
import { BackIcon } from '../icons/BackIcon'
import { CollapseIcon } from '../icons/CollapseIcon'
import { MoreIcon } from '../icons/MoreIcon'
import { KownipWordmark } from '../icons/KownipLogo'
import { KownipMark } from '../icons/KownipMark'
import { slideTo } from './slide'
import { useHideOnScroll } from './useHideOnScroll'
import { useSidebar } from './useSidebar'
import './Shell.css'

/** One destination in the side rail. `to` is a path in the app (with any mount point already in it). */
export interface ShellItem {
  to: string
  label: string
  /** A shorter name for the phone's tab bar, where there is little room. */
  short?: string
  icon: ReactNode
  /** Takes over the navigation (a page transition, say) instead of a plain link. */
  onSelect?: () => void
  /** A list of its own under the destination (Browse's pinned libraries and servers). Wide side rail only: the phone's
      tab bar and a collapsed side rail have no room for it. */
  sub?: ReactNode
  /** Folds `sub` away (it unfolds again when false). The page decides, usually from the route. */
  folded?: boolean
  /** Pressing the destination from one of its own pages goes to it, instead of folding `sub`. */
  leaveSub?: boolean
  /** A count on the icon (open issues, say). Nothing shows at 0. `badgeLabel` names it for screen readers. */
  badge?: number
  badgeLabel?: string
}

export interface ShellProps {
  /** The side rail's destinations, in the groups a divider separates. */
  groups: ShellItem[][]
  /** The link above the side rail that leaves this area for the rest of the app. */
  exit?: { href: string; label: string; onSelect?: (source?: 'keyboard') => void }
  /** Escape activates the exit when no menu or dialog is open. */
  exitOnEscape?: boolean
  /** Pages are keyed by route so each fades in. Where several routes are one page (tabs in the path), this maps them to one key so the page stays and its tabs animate. */
  pageKey?: (pathname: string) => string
  /** Where the mark and name in the header go. */
  brandHref: string
  brandLabel: string
  /** Extra class on the header bar. */
  barClassName?: string
  /** The header's middle. Without it, the middle from `ShellBar`. */
  middle?: ReactNode
  /** Header buttons just before the account menu. Without them, the actions from `ShellBar`. */
  actions?: ReactNode
  /** The account menu. */
  account: ReactNode
  /** On a phone only these destinations get a tab; the rest sit behind a More tab at `morePath`. Leave both out
      to give every destination a tab. */
  primary?: ReadonlySet<string>
  morePath?: string
  /** The client's phone chrome (a top bar and a bottom tab strip). At 760px and below it replaces the header and the
      side rail. `hidden` is true while the page scrolls down. Admin leaves it out and keeps its own frame. */
  phone?: (hidden: boolean) => ReactNode
  /** The phone top bar alone (the admin portal): at 760px and below it replaces the header, and the side rail stays.
      `hidden` is true while the page scrolls down. */
  phoneBar?: (hidden: boolean) => ReactNode
}

/** The destinations numbered by both rail shortcut modes, in visible order. */
export function visibleRailLinks(root: ParentNode): HTMLAnchorElement[] {
  return Array.from(root.querySelectorAll<HTMLAnchorElement>('.side-rail-list > li.exit > a, .side-rail-list > li > a[data-to]'))
    .filter((link) => link.getClientRects().length > 0)
}

/** Before a swipe the capsule does not glide: it is on the clicked item at once, so the swipe starts straight away and
    photographs it in its new place. */
function jumpCapsule(bar: HTMLElement, link: HTMLElement) {
  const pill = bar.querySelector<HTMLElement>('.side-rail-pill')
  if (!pill || link.offsetWidth === 0) return
  pill.style.transition = 'none'
  placeOn(bar, 'pill', link)
  bar.style.setProperty('--pill-on', '1')
  void getComputedStyle(pill).translate
  pill.style.transition = ''
}

/** What the side rail looked like on the page before. Some pages mount their own Shell, so a move between them rebuilds
    the side rail; remembering this lets the new one start where the old one was and then glide (capsule) or unfold
    (a sub-list) to where it should be, instead of appearing there. */
const before: { current?: string; folded: Record<string, boolean | undefined>; left: number } = { folded: {}, left: 0 }
/** True when the last side rail went away a moment ago (a move between two pages), not after a visit elsewhere. */
const rebuilt = () => Date.now() - before.left < 1000

// A shortcut can replace the whole shell while Alt is still held.
let shortcutHeld = false
let shortcutFocus = false
let shortcutElement: HTMLAnchorElement | undefined
let shortcutHref: string | undefined
function restoreRailFocus(element?: HTMLAnchorElement) {
  shortcutFocus = true
  shortcutElement = element
  shortcutHref = element?.getAttribute('href') ?? undefined
  window.setTimeout(() => { shortcutFocus = false; shortcutElement = undefined; shortcutHref = undefined }, 3000)
}
function trackShortcutHold() {
  if (shortcutHeld) return
  shortcutHeld = true
  const release = (event: KeyboardEvent | FocusEvent) => {
    if (event instanceof KeyboardEvent && event.altKey) return
    shortcutHeld = false
    window.removeEventListener('keyup', release)
    window.removeEventListener('blur', release)
  }
  window.addEventListener('keyup', release)
  window.addEventListener('blur', release)
}

/** A destination's own list, folded like an accordion. On a fresh mount it starts as it was on the last page and
    settles to the right state after the first paint, so it opens or closes with the transition. */
function SubList({ item }: { item: ShellItem }) {
  const [folded, setFolded] = useState((rebuilt() ? before.folded[item.to] : undefined) ?? item.folded)
  useEffect(() => {
    before.folded[item.to] = item.folded
    let second = 0
    const first = requestAnimationFrame(() => { second = requestAnimationFrame(() => setFolded(item.folded)) })
    return () => { cancelAnimationFrame(first); cancelAnimationFrame(second) }
  }, [item.to, item.folded])
  return <div className="side-rail-sub" data-folded={folded || undefined} inert={folded}><div className="side-rail-sub-in">{item.sub}</div></div>
}

/** A press this long on a tab, or a drag past SLOP, starts the magnifier. */
const HOLD_MS = 200
const SLOP = 8

function SideRail({ groups, exit, primary, morePath, open, onToggle }: Pick<ShellProps, 'groups' | 'exit' | 'primary' | 'morePath'> & { open: boolean; onToggle: () => void }) {
  const { pathname, search, key: visit } = useLocation()
  const navigate = useNavigate()
  const phone = usePhone()
  const place = useRef<() => void>(() => undefined)
  const first = useRef(true)
  // Pressing the destination you are on (or a page inside it) folds its list, and pressing it again unfolds it. The fold
  // lasts for this visit only: any navigation resets it, so coming back to the page (even to the same path) unfolds it.
  const [fold, setFold] = useState<{ visit: string; set: ReadonlySet<string> }>({ visit, set: new Set() })
  const collapsed = fold.visit === visit ? fold.set : new Set<string>()

  // Picking a tab under the pointer: its hover box clears first (CSS fades it), then the capsule moves to it.
  // The link stays "picked" until the pointer leaves, so the hover box does not come back under the capsule.
  const pickTimer = useRef(0)
  const picked = (link: HTMLElement, wait: boolean) => {
    const bar = nav.current
    link.setAttribute('data-picked', '')
    link.addEventListener('pointerleave', () => link.removeAttribute('data-picked'), { once: true })
    if (!bar || !wait) return
    bar.setAttribute('data-picked', '')
    window.clearTimeout(pickTimer.current)
    pickTimer.current = window.setTimeout(() => bar.removeAttribute('data-picked'), 700)
  }
  useEffect(() => () => window.clearTimeout(pickTimer.current), [])

  // The magnifier (see useMagnifier): a phone scrubs after a press and hold, or a sideways drag, along the
  // bottom bar; a wide screen has a mouse, and a drag down the side rail from any tab scrubs, with no hold.
  const tabs = (bar: HTMLElement) =>
    Array.from(bar.querySelectorAll<HTMLAnchorElement>('.side-rail-list a[data-to]')).filter((a) => a.offsetWidth > 0)
  const nav = useRef<HTMLElement>(null)
  const destinations = useRef({ groups, exit })
  useLayoutEffect(() => { destinations.current = { groups, exit } }, [groups, exit])
  const [keyHints, setKeyHints] = useState<Record<string, number>>({})
  const [goHints, setGoHints] = useState<Record<string, number>>({})
  const modifier = shortcutModifier()
  const hint = (key: string) => keyHints[key] ? <span className="side-rail-key-hint" aria-hidden="true"><Keycap>{modifier} {keyHints[key]}</Keycap></span> : null
  // The visible destinations are numbered in their on-screen order, including the exit and phone's More tab.
  useEffect(() => {
    const bar = nav.current
    if (!bar) return
    const clear = () => {
      bar.removeAttribute('data-key-hints')
      setKeyHints((current) => Object.keys(current).length ? {} : current)
    }
    const visibleLinks = () => visibleRailLinks(bar)
    const goHint = (event: Event) => {
      const numbers: Record<string, number> = {}
      if ((event as CustomEvent<boolean>).detail) visibleLinks().slice(0, 9).forEach((link, index) => { numbers[link.dataset.to ?? '__exit'] = index + 1 })
      setGoHints(numbers)
    }
    document.addEventListener('kow:go-hints', goHint)
    const goRail = (event: Event) => {
      const link = (event as CustomEvent<HTMLAnchorElement>).detail
      if (!bar.contains(link)) return
      const to = link.dataset.to
      if (!to) {
        const back = destinations.current.exit
        if (back?.onSelect) back.onSelect()
        else if (back?.href.startsWith('#')) void navigate(back.href.slice(1))
      } else if (to !== pathname) {
        const item = destinations.current.groups.flat().find((entry) => entry.to === to)
        restoreRailFocus()
        if (item?.onSelect) item.onSelect()
        else void slideTo(navigate, to, 'fade')
      }
    }
    document.addEventListener('kow:go-rail', goRail)
    const show = () => {
      const numbers: Record<string, number> = {}
      visibleLinks().slice(0, 9).forEach((link, index) => { numbers[link.dataset.to ?? '__exit'] = index + 1 })
      setKeyHints(numbers)
      bar.setAttribute('data-key-hints', '')
    }
    if (shortcutHeld) show()
    let focusFrame = 0
    if (shortcutFocus) focusFrame = requestAnimationFrame(() => {
      const nested = shortcutElement && bar.contains(shortcutElement) && !shortcutElement.closest('[inert]') ? shortcutElement :
        Array.from(bar.querySelectorAll<HTMLAnchorElement>('.side-rail-sub a')).find((link) => shortcutHref && link.getAttribute('href') === shortcutHref && !link.closest('[inert]'))
      ;(nested ?? visibleLinks().find((link) => link.getAttribute('aria-current') === 'page'))?.focus()
      shortcutFocus = false
      shortcutElement = undefined
      shortcutHref = undefined
    })
    const keydown = (event: KeyboardEvent) => {
      const target = event.target
      if (target instanceof Element && target.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"])')) { clear(); return }
      if (!event.defaultPrevented && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.isComposing &&
          target instanceof Element && bar.contains(target) && !document.querySelector('[role="dialog"], [role="menu"], dialog[open]')) {
        if (event.key === 'ArrowLeft') {
          const exit = destinations.current.exit
          const exitLink = bar.querySelector<HTMLAnchorElement>('.side-rail-list > li.exit > a')
          const currentLink = target.closest<HTMLAnchorElement>('a')
          if (event.repeat) { event.preventDefault(); return }
          if (currentLink?.closest('.side-rail-sub')) {
            const parent = currentLink.closest('.side-rail-sub')?.closest('li')?.querySelector<HTMLAnchorElement>(':scope > a[data-to]')
            if (parent) { event.preventDefault(); parent.focus(); return }
          }
          if (target.closest('.side-rail-list > li.exit')) {
            if (exit) {
              event.preventDefault()
              if (exit.onSelect) exit.onSelect('keyboard')
              else if (exit.href.startsWith('#')) void navigate(exit.href.slice(1))
              return
            }
          } else if (target.closest('.side-rail-list > li > a[data-to]') && exitLink) {
            event.preventDefault()
            exitLink.focus()
            return
          }
        }
        if (event.key === 'ArrowRight') {
          const main = bar.parentElement?.querySelector<HTMLElement>('main')
          const focusable = main?.querySelectorAll<HTMLElement>('a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])')
          const available = Array.from(focusable ?? []).filter((element) => !element.closest('[hidden], [inert], [aria-hidden="true"]') && element.getClientRects().length > 0)
          const destination = available.find((element) => element.closest('[data-rail-entry]')) ?? available[0]
          if (main) {
            event.preventDefault()
            ;(destination ?? main).focus({ preventScroll: true })
            destination?.scrollIntoView?.({ behavior: 'smooth', block: 'nearest', inline: 'nearest' })
            return
          }
        }
      }
      if (!event.defaultPrevented && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.isComposing && !event.repeat && (event.key.toLowerCase() === 'l' || event.key.toLowerCase() === 'h')) {
        if (document.querySelector('[role="dialog"], [role="menu"], dialog[open]')) return
        const to = event.key.toLowerCase() === 'l' ? '/library' : '/'
        event.preventDefault()
        if (to === '/library') restoreRailFocus()
        if (pathname !== to) void slideTo(navigate, to, 'fade')
        return
      }
      if (!event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey && target instanceof HTMLAnchorElement && bar.contains(target)) {
        if (event.key === 'Enter' && !event.repeat) restoreRailFocus(target.closest('.side-rail-sub') ? target : undefined)
        if (event.key === ' ') { event.preventDefault(); if (!event.repeat) { restoreRailFocus(target.closest('.side-rail-sub') ? target : undefined); target.click() } return }
        const step = event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : 0
        const links = Array.from(bar.querySelectorAll<HTMLAnchorElement>('.side-rail-list > li.exit > a, .side-rail-list > li > a[data-to], .side-rail-sub a'))
          .filter((link) => !link.closest('[inert]') && link.getClientRects().length > 0)
        const index = links.indexOf(target)
        if (step && index >= 0) { event.preventDefault(); links[(index + step + links.length) % links.length]?.focus(); return }
      }
      if (!event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.isComposing) { clear(); return }
      if (event.key === 'Alt') {
        if (!event.repeat) { trackShortcutHold(); show() }
        return
      }
      const match = /^Digit([1-9])$/.exec(event.code)
      if (!match || event.repeat || !bar.hasAttribute('data-key-hints')) return
      const link = visibleLinks()[Number(match[1]) - 1]
      if (!link) return
      event.preventDefault()
      restoreRailFocus()
      link.focus()
      link.click()
    }
    const keyup = (event: KeyboardEvent) => { if (!event.altKey) clear() }
    const startRailNavigation = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.isComposing || document.activeElement !== document.body || !['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(event.key)) return
      if (Array.from(document.querySelectorAll<HTMLElement>('[role="dialog"], [role="menu"], dialog[open]')).some((el) => el.getClientRects().length > 0)) return
      const current = Array.from(bar.querySelectorAll<HTMLAnchorElement>('.side-rail-sub a[aria-current="page"]'))
        .find((link) => !link.closest('[hidden], [inert], [aria-hidden="true"]') && link.getClientRects().length > 0)
        ?? visibleLinks().find((link) => link.getAttribute('aria-current') === 'page')
      if (!current) return
      event.preventDefault()
      event.stopPropagation()
      current.focus()
    }
    window.addEventListener('keydown', startRailNavigation, true)
    window.addEventListener('keydown', keydown)
    window.addEventListener('keyup', keyup)
    window.addEventListener('blur', clear)
    return () => { cancelAnimationFrame(focusFrame); document.removeEventListener('kow:go-hints', goHint); document.removeEventListener('kow:go-rail', goRail); window.removeEventListener('keydown', startRailNavigation, true); window.removeEventListener('keydown', keydown); window.removeEventListener('keyup', keyup); window.removeEventListener('blur', clear); bar.removeAttribute('data-key-hints') }
  }, [navigate, pathname])
  const origin = useRef<string | null>(null)
  const magnifier = useMagnifier(nav, {
    items: tabs,
    prefix: 'pill',
    stretchMax: 0.12,
    current: (bar) => tabs(bar).find((a) => a.getAttribute('aria-current') === 'page'),
    gesture: (event) => {
      const phone = !!window.matchMedia?.('(max-width: 860px)').matches
      if (!phone && event.pointerType === 'touch') return null
      return { vertical: !phone, slop: SLOP, hold: phone ? HOLD_MS : undefined }
    },
    // Dragging the lens over a page opens it behind the lens; letting go over nothing puts back the page it began on.
    onPreview: (tab) => {
      if (!tab) return
      origin.current ??= pathname
      const to = tab.dataset.to
      if (to && to !== pathname && !groups.flat().find((i) => i.to === to)?.onSelect) navigate(to)
    },
    onPick: (tab) => {
      origin.current = null
      const to = tab.dataset.to
      if (!to || to === pathname) place.current()
      else {
        // Released from a scrub: the lens is already there, so the hover box clears but the capsule does not wait.
        picked(tab, false)
        const custom = groups.flat().find((i) => i.to === to)?.onSelect
        if (custom) custom(); else void slideTo(navigate, to, 'fade')
      }
    },
    onCancel: () => {
      const back = origin.current
      origin.current = null
      if (back && back !== pathname) navigate(back)
      place.current()
    },
  })
  // The phone tab bar draws its current-page capsule as one element that slides to the active link,
  // so it is measured here and handed to CSS as variables. Hidden destinations have no box, and the
  // capsule fades out for them.
  useLayoutEffect(() => {
    const bar = nav.current
    if (!bar) return
    const placeCapsule = () => {
      if (bar.hasAttribute('data-scrub')) return // the lens is being dragged: it rests on the page when it is let go
      // A tab hidden on the phone keeps its aria-current but has no box, so take the first visible one.
      // The capsule rests on the innermost current link: a page in a destination's own list, not the destination itself,
      // which keeps only its colour. Links in a list come after their destination, so the last one wins.
      // A link in a folded list (the side rail's own, or a fold inside it) is hidden even while it keeps a box, so the
      // capsule goes back to its destination.
      const visible = Array.from(bar.querySelectorAll<HTMLElement>('a[aria-current="page"]'))
        .filter((el) => el.offsetWidth > 0 && !el.closest('.side-rail-sub[data-folded], .kow-collapse:not([data-open])'))
      const current = visible.find((el) => el.closest('.side-rail-sub')) ?? visible[0]
      if (current) bar.toggleAttribute('data-sub', !!current.closest('.side-rail-sub'))
      // A list that draws its own capsule (marked data-own-capsule, as the library tree is) shows the selection itself.
      if (!current || current.closest('[data-own-capsule]')) {
        bar.style.setProperty('--pill-on', '0')
        return
      }
      const to = current.dataset.to
      // A rebuilt side rail: the capsule starts on the item the last page had selected, then glides to this one.
      const from = first.current && rebuilt() && before.current && before.current !== to
        ? Array.from(bar.querySelectorAll<HTMLElement>('a[data-to]')).find((el) => el.dataset.to === before.current && el.offsetWidth > 0)
        : undefined
      first.current = false
      if (to) before.current = to
      if (from) {
        placeOn(bar, 'pill', from)
        bar.style.setProperty('--pill-on', '1')
        requestAnimationFrame(() => {
          bar.setAttribute('data-ready', '')
          requestAnimationFrame(() => placeOn(bar, 'pill', current))
        })
        return
      }
      placeOn(bar, 'pill', current)
      bar.style.setProperty('--pill-on', '1')
      // Skip the slide for the first placement and for resizes, so the capsule never sweeps in.
      requestAnimationFrame(() => bar.setAttribute('data-ready', ''))
    }
    place.current = placeCapsule
    placeCapsule()
    window.addEventListener('resize', placeCapsule)
    const list = bar.querySelector<HTMLElement>('.side-rail-list')
    let scrollTimer = 0
    const onListScroll = () => {
      bar.setAttribute('data-scrolling', '')
      placeCapsule()
      window.clearTimeout(scrollTimer)
      scrollTimer = window.setTimeout(() => bar.removeAttribute('data-scrolling'), 120)
    }
    list?.addEventListener('scroll', onListScroll, { passive: true })
    // Layout can change without a route change or a window resize: web fonts arriving, tabs being
    // shown or hidden, the browser's own toolbar. Watch the bar and its tabs so the capsule follows.
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(placeCapsule)
    observer?.observe(bar)
    const watched = new WeakSet<Element>()
    const watchAll = () => bar.querySelectorAll('a, .side-rail-sub, .kow-collapse').forEach((element) => {
      if (watched.has(element)) return
      watched.add(element)
      observer?.observe(element)
    })
    watchAll()
    // The current link can change without a route change (a page's own tabs live in the query) and a list can fold
    // without a resize event: follow the current-page and fold marks, and watch links that are added later.
    const marks = typeof MutationObserver === 'undefined' ? undefined : new MutationObserver((records) => {
      if (records.some((r) => r.type === 'childList')) watchAll()
      placeCapsule()
    })
    marks?.observe(bar, { subtree: true, childList: true, attributes: true, attributeFilter: ['aria-current', 'data-folded', 'data-open'] })
    // Follow a moving row directly while its sublist folds; otherwise each resize restarts the capsule's slide.
    const folding = (event: TransitionEvent) => {
      const target = event.target
      if (!(target instanceof HTMLElement) || event.propertyName !== 'grid-template-rows') return
      if (!target.classList.contains('side-rail-sub') && !target.classList.contains('kow-collapse')) return
      if (event.type === 'transitionrun') bar.setAttribute('data-folding', '')
      else bar.removeAttribute('data-folding')
      placeCapsule()
    }
    bar.addEventListener('transitionrun', folding)
    bar.addEventListener('transitionend', folding)
    bar.addEventListener('transitioncancel', folding)
    void document.fonts?.ready.then(placeCapsule)
    return () => {
      window.removeEventListener('resize', placeCapsule)
      list?.removeEventListener('scroll', onListScroll)
      window.clearTimeout(scrollTimer)
      bar.removeAttribute('data-scrolling')
      observer?.disconnect()
      marks?.disconnect()
      bar.removeEventListener('transitionrun', folding)
      bar.removeEventListener('transitionend', folding)
      bar.removeEventListener('transitioncancel', folding)
      bar.removeAttribute('data-folding')
    }
  }, [pathname, search, primary])

  const isMore = (pathname: string) =>
    !!primary && !!morePath && (pathname === morePath || groups.flat().some((item) => !primary.has(item.to) && (pathname === item.to || pathname.startsWith(`${item.to}/`))))

  return (
    <nav
      className="side-rail"
      id="main-nav"
      aria-label="Main"
      data-material="side-rail"
      ref={nav}
      {...magnifier}
    >
      <span className="side-rail-pill" aria-hidden="true" />
      <ul className="side-rail-list">
        {/* Leaves this area for the rest of the app. Not a destination, so the capsule and magnifier skip it. */}
        {exit && (
          <>
            <li className="exit">
              <a href={exit.href} aria-label={exit.label} onClick={(e) => {
                if (exit.onSelect && !e.metaKey && !e.ctrlKey && !e.shiftKey) {
                  e.preventDefault()
                  // The capsule goes up to the exit first; the swipe then starts at once.
                  if (nav.current) jumpCapsule(nav.current, e.currentTarget)
                  exit.onSelect()
                }
              }}>
                <BackIcon />
                {hint('__exit')}
                {goHints.__exit && <span className="side-rail-go-hint" aria-hidden="true"><Keycap>{goHints.__exit}</Keycap></span>}
                <span className="lbl" style={{ '--len': exit.label.length } as CSSProperties}>{exit.label}</span>
                <span className="tip" aria-hidden="true" data-material="tip">{exit.label}</span>
              </a>
            </li>
            <li className="gap" aria-hidden="true" />
          </>
        )}
        {groups.map((group, n) => (
          <Fragment key={n}>
            {n > 0 && <li className="gap" aria-hidden="true" />}
            {group.map((item) => (
              <li key={item.to} className={primary && !primary.has(item.to) ? 'secondary' : undefined}>
                <NavLink
                  to={item.to}
                  data-to={item.to}
                  aria-label={item.badge ? `${item.label}, ${item.badgeLabel ?? item.badge}` : item.label}
                  onClick={(event) => {
                    // On the destination or anywhere inside it (a library under Browse), pressing it folds its list instead of leaving the page.
                    if (item.to === pathname || (item.sub && !item.leaveSub && pathname.startsWith(`${item.to}/`))) {
                      if (event.metaKey || event.ctrlKey || event.shiftKey) return
                      event.preventDefault()
                      if (item.sub) { const next = new Set(collapsed); if (!next.delete(item.to)) next.add(item.to); setFold({ visit, set: next }) }
                      return
                    }
                    picked(event.currentTarget, true)
                    if (event.metaKey || event.ctrlKey || event.shiftKey) return
                    event.preventDefault()
                    // The route changes after a fade, a swipe or a chunk load, so the capsule is sent now rather than when it does.
                    // For a swipe it rides out with the old side rail, and the new side rail's capsule arrives at its own item.
                    if (nav.current) {
                      if (item.onSelect) jumpCapsule(nav.current, event.currentTarget)
                      else {
                        // A preceding expanded list will fold on navigation, moving this destination upwards.
                        const shifting = Array.from(nav.current.querySelectorAll<HTMLElement>('.side-rail-sub:not([data-folded])')).some((sub) =>
                          sub.offsetHeight > 0 && !!(sub.compareDocumentPosition(event.currentTarget) & Node.DOCUMENT_POSITION_FOLLOWING))
                        if (!shifting) placeOn(nav.current, 'pill', event.currentTarget)
                      }
                    }
                    if (item.onSelect) item.onSelect(); else void slideTo(navigate, item.to, 'fade')
                  }}
                >
                  {item.icon}
                  {item.badge ? <span className="side-rail-badge" aria-hidden="true">{item.badge > 99 ? '99+' : item.badge}</span> : null}
                  {hint(item.to)}
                  {goHints[item.to] && <span className="side-rail-go-hint" aria-hidden="true"><Keycap>{goHints[item.to]}</Keycap></span>}
                  <span className="lbl" style={{ '--len': (phone ? (item.short ?? item.label) : item.label).length } as CSSProperties}>{phone ? (item.short ?? item.label) : item.label}</span>
                  <span className="tip" aria-hidden="true" data-material="tip">
                    {item.label}
                  </span>
                </NavLink>
                {item.sub && <SubList item={{ ...item, folded: item.folded || collapsed.has(item.to) }} />}
              </li>
            ))}
          </Fragment>
        ))}
        {/* Phone only: the rest of the destinations live on their own screen. */}
        {morePath && (
          <li className="more">
            <Link to={morePath} data-to={morePath} aria-label="More" aria-current={isMore(pathname) ? 'page' : undefined}>
              <MoreIcon />
              {hint(morePath)}
              {goHints[morePath] && <span className="side-rail-go-hint" aria-hidden="true"><Keycap>{goHints[morePath]}</Keycap></span>}
              <span className="lbl">More</span>
            </Link>
          </li>
        )}
      </ul>
      {/* Desktop only: collapses the side rail to icons or expands it again. The phone's bar has no wide state. */}
      <button
        type="button"
        className="side-rail-toggle"
        aria-label="Collapse sidebar"
        aria-expanded={open}
        aria-controls="main-nav"
        onClick={onToggle}
      >
        <CollapseIcon />
        {/* Wide: the words appear beside the icon on hover. Narrow: there is no room, so a tooltip says "Expand". */}
        {open
          ? <span className="hint" aria-hidden="true">Collapse</span>
          : <span className="tip" aria-hidden="true" data-material="tip">Expand sidebar</span>}
      </button>
    </nav>
  )
}

/** The page frame the admin portal and the user preferences page share: a floating header, the side rail down the
    left (a tab bar on a phone) and the canvas the page scrolls in. The caller supplies the destinations and
    the header's account menu; the routes inside render through an Outlet. */
/** The header's middle and actions when a Shell gives none: the app puts its top nav (with Search) and its Lounge button
    here once, so the admin portal (which cannot import the app) shows the same header. */
export const ShellBar = createContext<{ middle?: ReactNode; actions?: ReactNode }>({})

export function Shell(props: ShellProps & { children?: ReactNode }) {
  const bar = useContext(ShellBar)
  const sidebar = useSidebar()
  const { pathname } = useLocation()
  const canvas = useRef<HTMLElement>(null)
  // Only the phone layout acts on this; wider screens keep the header where it is.
  const headerHidden = useHideOnScroll(canvas, pathname)

  useEffect(() => {
    if (!props.exitOnEscape || !props.exit) return
    const exit = props.exit
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey ||
          document.querySelector('dialog[open], [role="dialog"], [role="menu"]')) return
      event.preventDefault()
      if (exit.onSelect) exit.onSelect('keyboard')
      else window.location.href = exit.href
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [props.exitOnEscape, props.exit])

  // The CSS is scoped to this mark, so none of its rules reach the client's other screens.
  useLayoutEffect(() => {
    const root = document.documentElement
    root.dataset.shell = ''
    return () => { delete root.dataset.shell; before.left = Date.now() }
  }, [])

  // The canvas outlives route changes, so it would keep the last page's scroll position: every page
  // opens at the top instead. (Set before paint, so the old offset never shows.)
  useLayoutEffect(() => {
    if (canvas.current) canvas.current.scrollTop = 0
  }, [pathname])

  // The canvas scrolls under the header, so its scrollbar is not subtracted from the header's width the way
  // it is on a page where the whole page scrolls. Hand the scrollbar's width to the header so its right
  // edge lines up with the content.
  const shell = useRef<HTMLDivElement>(null)
  useLayoutEffect(() => {
    const el = canvas.current
    const root = shell.current
    if (!el || !root) return
    const measure = () => root.style.setProperty('--sb', `${el.offsetWidth - el.clientWidth}px`)
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const watcher = new ResizeObserver(measure)
    watcher.observe(el)
    if (el.firstElementChild) watcher.observe(el.firstElementChild)
    return () => watcher.disconnect()
  }, [pathname])

  return (
    <div ref={shell} className={`app${sidebar.animate ? ' anim' : ''}`} data-side-rail={sidebar.open ? 'open' : 'closed'} data-header={headerHidden ? 'hidden' : 'shown'} data-phone-chrome={props.phone ? '' : undefined} data-phone-bar={props.phoneBar ? '' : undefined}>
      <header className={`topbar${props.barClassName ? ` ${props.barClassName}` : ''}`} data-material="bar">
        <a className="brand" href={props.brandHref} aria-label={props.brandLabel}>
          <KownipWordmark className="brand-name" aria-hidden="true" />
          <KownipMark className="brand-mark" aria-hidden="true" />
        </a>
        {props.middle ?? bar.middle}
        <div className="h-actions">
          {props.actions ?? bar.actions}
          {props.account}
        </div>
      </header>
      <SideRail groups={props.groups} exit={props.exit} primary={props.primary} morePath={props.morePath} open={sidebar.open} onToggle={sidebar.toggle} />
      {props.phone?.(headerHidden)}
      {props.phoneBar?.(headerHidden)}
      <main className="canvas" ref={canvas} tabIndex={-1}>
        {/* keyed by route so each page fades in instead of switching abruptly */}
        <div className="page" key={props.pageKey ? props.pageKey(pathname) : pathname}>
          {props.children ?? <Outlet />}
        </div>
      </main>
    </div>
  )
}
