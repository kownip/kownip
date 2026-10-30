import { Fragment, useEffect, useLayoutEffect, useRef } from 'react'
import { Link, NavLink, useLocation, useNavigate, type NavigateFunction } from 'react-router'
import { placeOn, useMagnifier } from '../hooks/useMagnifier'
import { useNavPrimary } from '../hooks/useNavPrimary'
import { CollapseIcon, NavIcon } from '../icons'
import { isMorePath, MORE_PATH, NAV_GROUPS } from './navItems'
import './Sidebar.css'

/** A press this long on a tab, or a drag past SLOP, starts the magnifier. */
const HOLD_MS = 200
const SLOP = 8

export function Sidebar({ open, onToggle }: { open: boolean; onToggle: () => void }) {
  const { pathname } = useLocation()
  const primary = useNavPrimary()
  const navigate: NavigateFunction = useNavigate()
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
    Array.from(bar.querySelectorAll<HTMLAnchorElement>('.rail-list a')).filter((a) => a.offsetWidth > 0)
  const nav = useRef<HTMLElement>(null)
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
    onPick: (tab) => {
      const to = tab.dataset.to
      if (!to || to === pathname) place.current()
      else {
        // Released from a scrub: the lens is already there, so the hover box clears but the capsule does not wait.
        picked(tab, false)
        navigate(to)
      }
    },
    onCancel: () => place.current(),
  })
  // The phone tab bar draws its current-page capsule as one element that slides to the active link,
  // so it is measured here and handed to CSS as variables. Hidden destinations have no box, and the
  // capsule fades out for them.
  useLayoutEffect(() => {
    const bar = nav.current
    if (!bar) return
    const placeCapsule = () => {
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
        {NAV_GROUPS.map((group, n) => (
          <Fragment key={n}>
            {n > 0 && <li className="gap" aria-hidden="true" />}
            {group.map((item) => (
              <li key={item.to} className={`${item.icon}${primary.has(item.to) ? '' : ' secondary'}`}>
                <NavLink
                  to={item.to}
                  data-to={item.to}
                  aria-label={item.label}
                  onClick={(event) => { if (item.to !== pathname) picked(event.currentTarget, true) }}
                >
                  <NavIcon name={item.icon} />
                  <span className="lbl">{item.label}</span>
                  <span className="tip" aria-hidden="true" data-material="tip">
                    {item.label}
                  </span>
                </NavLink>
              </li>
            ))}
          </Fragment>
        ))}
        {/* Phone only: the rest of the destinations live on their own screen. */}
        <li className="more">
          <Link to={MORE_PATH} data-to={MORE_PATH} aria-label="More" aria-current={isMorePath(pathname, primary) ? 'page' : undefined}>
            <NavIcon name="more" />
            <span className="lbl">More</span>
          </Link>
        </li>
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
