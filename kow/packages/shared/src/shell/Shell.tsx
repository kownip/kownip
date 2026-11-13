import { Fragment, useEffect, useLayoutEffect, useRef, type CSSProperties, type ReactNode } from 'react'
import { Link, NavLink, Outlet, useLocation, useNavigate } from 'react-router'
import { useMagnifier, placeOn } from '../hooks/useMagnifier'
import { usePhone } from '../hooks/usePhone'
import { BackIcon } from '../icons/BackIcon'
import { CollapseIcon } from '../icons/CollapseIcon'
import { MoreIcon } from '../icons/MoreIcon'
import { KowMark } from '../icons/KowMark'
import { slideTo } from './slide'
import { useHideOnScroll } from './useHideOnScroll'
import { useSidebar } from './useSidebar'
import './Shell.css'

/** One destination in the rail. `to` is a path in the app (with any mount point already in it). */
export interface ShellItem {
  to: string
  label: string
  /** A shorter name for the phone's tab bar, where there is little room. */
  short?: string
  icon: ReactNode
  /** Takes over the navigation (a page transition, say) instead of a plain link. */
  onSelect?: () => void
  /** A list of its own under the destination (Browse's pinned libraries and servers). Wide rail only: the phone's
      tab bar and a collapsed rail have no room for it. */
  sub?: ReactNode
  /** Folds `sub` away (it unfolds again when false). The page decides, usually from the route. */
  folded?: boolean
}

export interface ShellProps {
  /** The rail's destinations, in the groups a divider separates. */
  groups: ShellItem[][]
  /** The link above the rail that leaves this area for the rest of the app. */
  exit?: { href: string; label: string; onSelect?: () => void }
  /** Where the mark and name in the header go. */
  brandHref: string
  brandLabel: string
  /** Extra class on the header bar (the admin search marks it while open). */
  barClassName?: string
  /** The header's middle: the admin portal's search field. */
  middle?: ReactNode
  /** Header buttons just before the account menu. */
  actions?: ReactNode
  /** The account menu. */
  account: ReactNode
  /** On a phone only these destinations get a tab; the rest sit behind a More tab at `morePath`. Leave both out
      to give every destination a tab. */
  primary?: ReadonlySet<string>
  morePath?: string
}

/** Before a swipe the capsule does not glide: it is on the clicked item at once, so the swipe starts straight away and
    photographs it in its new place. */
function jumpCapsule(bar: HTMLElement, link: HTMLElement) {
  const pill = bar.querySelector<HTMLElement>('.rail-pill')
  if (!pill || link.offsetWidth === 0) return
  pill.style.transition = 'none'
  placeOn(bar, 'pill', link)
  bar.style.setProperty('--pill-on', '1')
  void getComputedStyle(pill).translate
  pill.style.transition = ''
}

/** A press this long on a tab, or a drag past SLOP, starts the magnifier. */
const HOLD_MS = 200
const SLOP = 8

function Rail({ groups, exit, primary, morePath, open, onToggle }: Pick<ShellProps, 'groups' | 'exit' | 'primary' | 'morePath'> & { open: boolean; onToggle: () => void }) {
  const { pathname } = useLocation()
  const navigate = useNavigate()
  const phone = usePhone()
  const place = useRef<() => void>(() => undefined)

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
  // bottom bar; a wide screen has a mouse, and a drag down the rail from any tab scrubs, with no hold.
  const tabs = (bar: HTMLElement) =>
    Array.from(bar.querySelectorAll<HTMLAnchorElement>('.rail-list a[data-to]')).filter((a) => a.offsetWidth > 0)
  const nav = useRef<HTMLElement>(null)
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
      const current = Array.from(bar.querySelectorAll<HTMLElement>('a[aria-current="page"]')).find((el) => el.offsetWidth > 0)
      if (!current) {
        bar.style.setProperty('--pill-on', '0')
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
    // Layout can change without a route change or a window resize: web fonts arriving, tabs being
    // shown or hidden, the browser's own toolbar. Watch the bar and its tabs so the capsule follows.
    const observer = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(placeCapsule)
    observer?.observe(bar)
    bar.querySelectorAll('a').forEach((link) => observer?.observe(link))
    void document.fonts?.ready.then(placeCapsule)
    return () => {
      window.removeEventListener('resize', placeCapsule)
      observer?.disconnect()
    }
  }, [pathname, primary])

  const isMore = (pathname: string) =>
    !!primary && !!morePath && (pathname === morePath || groups.flat().some((item) => !primary.has(item.to) && (pathname === item.to || pathname.startsWith(`${item.to}/`))))

  return (
    <nav
      className="rail"
      id="main-nav"
      aria-label="Main"
      data-material="rail"
      ref={nav}
      {...magnifier}
    >
      <span className="rail-pill" aria-hidden="true" />
      <ul className="rail-list">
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
                  aria-label={item.label}
                  onClick={(event) => {
                    if (item.to === pathname) return
                    picked(event.currentTarget, true)
                    if (event.metaKey || event.ctrlKey || event.shiftKey) return
                    event.preventDefault()
                    // The route changes after a fade, a swipe or a chunk load, so the capsule is sent now rather than when it does.
                    // For a swipe it rides out with the old rail, and the new rail's capsule arrives at its own item.
                    if (nav.current) {
                      if (item.onSelect) jumpCapsule(nav.current, event.currentTarget)
                      else placeOn(nav.current, 'pill', event.currentTarget)
                    }
                    if (item.onSelect) item.onSelect(); else void slideTo(navigate, item.to, 'fade')
                  }}
                >
                  {item.icon}
                  <span className="lbl" style={{ '--len': (phone ? (item.short ?? item.label) : item.label).length } as CSSProperties}>{phone ? (item.short ?? item.label) : item.label}</span>
                  <span className="tip" aria-hidden="true" data-material="tip">
                    {item.label}
                  </span>
                </NavLink>
                {item.sub && <div className="rail-sub" data-folded={item.folded || undefined} inert={item.folded}><div className="rail-sub-in">{item.sub}</div></div>}
              </li>
            ))}
          </Fragment>
        ))}
        {/* Phone only: the rest of the destinations live on their own screen. */}
        {morePath && (
          <li className="more">
            <Link to={morePath} data-to={morePath} aria-label="More" aria-current={isMore(pathname) ? 'page' : undefined}>
              <MoreIcon />
              <span className="lbl">More</span>
            </Link>
          </li>
        )}
      </ul>
      {/* Desktop only: collapses the rail to icons or expands it again. The phone's bar has no wide state. */}
      <button
        type="button"
        className="rail-toggle"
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

/** The page frame the admin portal and the user preferences page share: a floating header, the rail down the
    left (a tab bar on a phone) and the canvas the page scrolls in. The caller supplies the destinations and
    the header's account menu; the routes inside render through an Outlet. */
export function Shell(props: ShellProps & { children?: ReactNode }) {
  const sidebar = useSidebar()
  const { pathname } = useLocation()
  const canvas = useRef<HTMLElement>(null)
  // Only the phone layout acts on this; wider screens keep the header where it is.
  const headerHidden = useHideOnScroll(canvas, pathname)

  // The CSS is scoped to this mark, so none of its rules reach the client's other screens.
  useLayoutEffect(() => {
    const root = document.documentElement
    root.dataset.shell = ''
    return () => { delete root.dataset.shell }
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
    <div ref={shell} className={`app${sidebar.animate ? ' anim' : ''}`} data-rail={sidebar.open ? 'open' : 'closed'} data-header={headerHidden ? 'hidden' : 'shown'}>
      <header className={`topbar${props.barClassName ? ` ${props.barClassName}` : ''}`} data-material="bar">
        <a className="brand" href={props.brandHref} aria-label={props.brandLabel}>
          <KowMark />
          <span className="wm">KOW</span>
        </a>
        {props.middle}
        <div className="h-actions">
          {props.actions}
          {props.account}
        </div>
      </header>
      <Rail groups={props.groups} exit={props.exit} primary={props.primary} morePath={props.morePath} open={sidebar.open} onToggle={sidebar.toggle} />
      <main className="canvas" ref={canvas}>
        {/* keyed by route so each page fades in instead of switching abruptly */}
        <div className="page" key={pathname}>
          {props.children ?? <Outlet />}
        </div>
      </main>
    </div>
  )
}
