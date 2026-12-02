// The client's phone chrome, at 760px and below: the shared top bar (PhoneTopBar in shared: the mark, a search field, the
// account menu; Lounge Rooms is on the More page) and the bottom tab bar (Home, Library). More opens from the avatar in the top bar. Home, a title, More and the Shell pages (Library, Search, Preferences) all use it.
import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { Link, useLocation, useNavigate } from 'react-router'
import { BrowseIcon, HomeIcon, PHONE_QUERY, PhoneTopBar, placeOn, usePhoneLayout, slideTo, useHideOnScroll, useMagnifier } from '@kow/shared'
import { PhoneAccount } from './PhoneAccount'
import './PhoneChrome.css'

export { PHONE_QUERY, PhoneTopBar, usePhoneLayout }

export type PhoneTab = 'home' | 'library'

/** The phone top bar's right slot (App gives it through PhoneBarActions): the account menu only. On a phone Lounge Rooms
    opens from the More page, not from the bar. */
export const PHONE_BAR_ACTIONS = <PhoneAccount />

/** The tab to mark for a route: Library for `library/*`, Home for `/`. Other pages (More and the pages under it, a title,
    Search) mark none. */
export function currentTab(pathname: string): PhoneTab | null {
  if (pathname === '/' || pathname === '') return 'home'
  if (pathname === '/library' || pathname.startsWith('/library/')) return 'library'
  return null
}

const TABS: { key: PhoneTab; to: string; label: string; icon: ReactNode }[] = [
  { key: 'home', to: '/', label: 'Home', icon: <HomeIcon /> },
  { key: 'library', to: '/library', label: 'Library', icon: <BrowseIcon /> },
]

/** Scrolls the page back to the top: the Shell's canvas when there is one, else the window. */
function scrollToTop() {
  const smooth = !window.matchMedia?.('(prefers-reduced-motion: reduce)').matches
  const canvas = document.querySelector<HTMLElement>('.app > .canvas')
  const target: HTMLElement | Window = canvas ?? window
  target.scrollTo?.({ top: 0, behavior: smooth ? 'smooth' : 'auto' })
}

const HOLD_MS = 200
const SLOP = 8

/** The bottom tab bar: Home, Library. It is the settings pages' phone tab bar (the Shell's side rail CSS): a floating
    rounded bar with the current tab in one sliding capsule; press and hold, or drag along it, to scrub with the magnifier. */
export function PhoneTabs({ hidden = false }: { hidden?: boolean } = {}) {
  const { pathname } = useLocation()
  const navigate = useNavigate()
  const bar = useRef<HTMLElement>(null)
  const current = currentTab(pathname)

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
  }, [pathname])

  // The same bar as the settings pages: the Shell's phone side rail (Shell.css), in a `.ph-rail` box.
  return (
    <div className="ph-rail" data-hidden={hidden || undefined}>
      <nav ref={bar} className="side-rail" aria-label="Main" data-material="side-rail" {...magnifier}>
        <span className="side-rail-pill" aria-hidden="true" />
        <ul className="side-rail-list">
          {TABS.map((tab) => (
            <li key={tab.key}>
              <Link to={tab.to} data-to={tab.to} aria-current={current === tab.key ? 'page' : undefined}
                onClick={(event) => {
                  if (event.metaKey || event.ctrlKey || event.shiftKey) return
                  event.preventDefault()
                  if (current !== tab.key && bar.current) placeOn(bar.current, 'pill', event.currentTarget)
                  go(tab.to)
                }}>
                {tab.icon}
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
