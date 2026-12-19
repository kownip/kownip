// The client's phone chrome, at 760px and below: the shared top bar (PhoneTopBar in shared: the mark, a search field, the
// buttons at the right) and the bottom tab bar (Home, Library, Calendar while it is on, and Watch Party while it is on and placed in the bottom bar). More opens from the avatar in the top bar. Home, a title, More and the Shell pages (Library, Search, Preferences) all use it.
import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { Link, useLocation, useNavigate } from 'react-router'
import { BrowseIcon, CalendarIcon, HomeIcon, WatchPartyIcon, PHONE_QUERY, PhoneTopBar, placeOn, usePhoneLayout, slideTo, useHideOnScroll, useMagnifier, scrollBehavior } from '@kow/shared'
import { useCalendarEnabled } from '../calendar/settings'
import { useWatchPartyEnabled, useWatchPartyPlace } from '../watch-party/enabled'
import { useWatchParty } from '../watch-party/useWatchParty'
import { PhoneAccount } from './PhoneAccount'
import { PhoneWatchPartyButton } from './PhoneWatchParty'
import './PhoneChrome.css'

export { PHONE_QUERY, PhoneTopBar, usePhoneLayout }

export type PhoneTab = 'home' | 'library' | 'calendar' | 'watchParty'

/** The buttons at the right of the phone top bar: `extra`, the Watch Party button (only while Watch Party is on and placed in the top bar), then the account button. */
export function PhoneBarButtons({ extra }: { extra?: ReactNode }) {
  return <>{extra}<PhoneWatchPartyButton /><PhoneAccount /></>
}

/** The phone top bar's right slot (App gives it through PhoneBarActions). */
export const PHONE_BAR_ACTIONS = <PhoneBarButtons />

/** The tab to mark for a route: Library for `library/*`, Calendar for `calendar`, Watch Party for `watch-party/*`, Home for `/`. Other pages (More and the pages under it, a title,
    Search) mark none. */
export function currentTab(pathname: string): PhoneTab | null {
  if (pathname === '/' || pathname === '') return 'home'
  if (pathname === '/library' || pathname.startsWith('/library/')) return 'library'
  if (pathname === '/calendar') return 'calendar'
  if (pathname === '/watch-party' || pathname.startsWith('/watch-party/')) return 'watchParty'
  return null
}

interface Tab { key: PhoneTab; to: string; label: string; icon: ReactNode }

const TABS: Tab[] = [
  { key: 'home', to: '/', label: 'Home', icon: <HomeIcon /> },
  { key: 'library', to: '/library', label: 'Library', icon: <BrowseIcon /> },
]

const CALENDAR_TAB: Tab = { key: 'calendar', to: '/calendar', label: 'Calendar', icon: <CalendarIcon /> }
const WATCH_PARTY_TAB: Tab = { key: 'watchParty', to: '/watch-party', label: 'Watch Party', icon: <WatchPartyIcon /> }

/** Scrolls the page back to the top: the Shell's canvas when there is one, else the window. */
function scrollToTop() {
  const canvas = document.querySelector<HTMLElement>('.app > .canvas')
  const target: HTMLElement | Window = canvas ?? window
  target.scrollTo?.({ top: 0, behavior: scrollBehavior() })
}

const HOLD_MS = 200
const SLOP = 8

/** The bottom tab bar: Home, Library, and Calendar and Watch Party while they are on. It is the settings pages' phone tab bar (the Shell's side rail CSS): a floating
    rounded bar with the current tab in one sliding capsule; press and hold, or drag along it, to scrub with the magnifier. */
export function PhoneTabs({ hidden = false }: { hidden?: boolean } = {}) {
  const { pathname } = useLocation()
  const navigate = useNavigate()
  const bar = useRef<HTMLElement>(null)
  const current = currentTab(pathname)
  const [calendarOn] = useCalendarEnabled()
  const enabled = useWatchPartyEnabled()
  const placement = useWatchPartyPlace()
  const watchPartyOn = enabled && placement === 'bottom'
  const inRoom = !!useWatchParty()?.room
  const tabs = [...TABS, ...(calendarOn ? [CALENDAR_TAB] : []), ...(watchPartyOn ? [WATCH_PARTY_TAB] : [])]

  // The mini player and the toasts read this mark to sit above the strip.
  useLayoutEffect(() => {
    const root = document.documentElement
    root.dataset.phoneTabs = ''
    return () => { delete root.dataset.phoneTabs }
  }, [])

  const go = (to: string) => {
    if (currentTab(to) === current && to === pathname) { scrollToTop(); return }
    void slideTo(navigate, to, 'fade')
  }

  const links = (el: HTMLElement) => Array.from(el.querySelectorAll<HTMLAnchorElement>('a[data-to]'))
  const place = useRef<() => void>(() => undefined)
  const magnifier = useMagnifier(bar, {
    items: links,
    prefix: 'pill',
    stretchMax: 0.12,
    current: (el) => links(el).find((a) => a.getAttribute('aria-current') === 'page'),
    gesture: (event) => (event.pointerType === 'mouse' ? null : { vertical: false, slop: SLOP, hold: HOLD_MS }),
    onPick: (tab) => {
      const to = tab.dataset.to
      if (to && to !== pathname) go(to)
      else place.current()
    },
    onCancel: () => place.current(),
  })

  useLayoutEffect(() => {
    const el = bar.current
    if (!el) return
    const rest = () => {
      if (el.hasAttribute('data-scrub')) return
      const link = links(el).find((a) => a.getAttribute('aria-current') === 'page')
      if (!link) { el.style.setProperty('--pill-on', '0'); return }
      placeOn(el, 'pill', link)
      el.style.setProperty('--pill-on', '1')
    }
    place.current = rest
    rest()
    // The first placement does not slide in; later ones do.
    const frame = requestAnimationFrame(() => el.setAttribute('data-ready', ''))
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(rest)
    observer?.observe(el)
    void document.fonts?.ready.then(rest)
    return () => { cancelAnimationFrame(frame); observer?.disconnect() }
  }, [pathname, calendarOn, watchPartyOn])

  // The same bar as the settings pages: the Shell's phone side rail (Shell.css), in a `.ph-rail` box.
  return (
    <div className="ph-rail" data-hidden={hidden || undefined}>
      <nav ref={bar} className="side-rail" aria-label="Main" data-material="side-rail" {...magnifier}>
        <span className="side-rail-pill" aria-hidden="true" />
        <ul className="side-rail-list">
          {tabs.map((tab) => (
            <li key={tab.key}>
              <Link to={tab.to} data-to={tab.to} aria-label={tab.key === 'watchParty' && inRoom ? 'Watch Party, in a room' : undefined} aria-current={current === tab.key ? 'page' : undefined}
                onClick={(event) => {
                  if (event.metaKey || event.ctrlKey || event.shiftKey) return
                  event.preventDefault()
                  if (current !== tab.key && bar.current) placeOn(bar.current, 'pill', event.currentTarget)
                  go(tab.to)
                }}>
                {tab.icon}
                {tab.key === 'watchParty' && inRoom && <span className="ph-live" aria-hidden="true" />}
                <span className="lbl">{tab.label}</span>
              </Link>
            </li>
          ))}
        </ul>
      </nav>
    </div>
  )
}

/** The top bar and the tab strip, at phone width only (nothing above 760px). */
export function PhoneChrome({ hidden, onBack }: { hidden: boolean; onBack?: () => void }) {
  const phone = usePhoneLayout()
  if (!phone) return null
  return (
    <>
      <PhoneTopBar hidden={hidden} onBack={onBack} />
      <PhoneTabs hidden={hidden} />
    </>
  )
}

/** The phone chrome for a page that scrolls the window (Home, a title, More), with its own hide-on-scroll. */
export function WindowPhoneChrome({ onBack }: { onBack?: () => void }) {
  const { pathname } = useLocation()
  const hidden = useHideOnScroll('window', pathname)
  return <PhoneChrome hidden={hidden} onBack={onBack} />
}
