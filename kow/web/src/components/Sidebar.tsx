import { Fragment, useLayoutEffect, useRef } from 'react'
import { Link, NavLink, useLocation } from 'react-router'
import { useNavPrimary } from '../hooks/useNavPrimary'
import { NavIcon } from './icons'
import { isMorePath, MORE_PATH, NAV_GROUPS } from './navItems'
import './Sidebar.css'

export function Sidebar() {
  const nav = useRef<HTMLElement>(null)
  const { pathname } = useLocation()
  const primary = useNavPrimary()

  // The phone tab bar draws its current-page capsule as one element that slides to the active link,
  // so it is measured here and handed to CSS as variables. Hidden destinations have no box, and the
  // capsule fades out for them.
  useLayoutEffect(() => {
    const bar = nav.current
    if (!bar) return
    const place = () => {
      // A tab hidden on the phone keeps its aria-current but has no box, so take the first visible one.
      const boxes = Array.from(bar.querySelectorAll<HTMLElement>('a[aria-current="page"]'))
        .map((el) => el.getBoundingClientRect())
        .filter((rect) => rect.width > 0)
      const box = boxes[0]
      const barBox = bar.getBoundingClientRect()
      if (!box) {
        bar.style.setProperty('--pill-on', '0')
        return
      }
      bar.style.setProperty('--pill-x', `${Math.round(box.left - barBox.left - bar.clientLeft)}px`)
      bar.style.setProperty('--pill-w', `${Math.round(box.width)}px`)
      bar.style.setProperty('--pill-on', '1')
      // Skip the slide for the first placement and for resizes, so the capsule never sweeps in.
      requestAnimationFrame(() => bar.setAttribute('data-ready', ''))
    }
    place()
    window.addEventListener('resize', place)
    return () => window.removeEventListener('resize', place)
  }, [pathname])

  return (
    <nav className="rail" id="main-nav" aria-label="Main" ref={nav}>
      <span className="rail-pill" aria-hidden="true" />
      <ul className="rail-list">
        {NAV_GROUPS.map((group, n) => (
          <Fragment key={n}>
            {n > 0 && <li className="gap" aria-hidden="true" />}
            {group.map((item) => (
              <li key={item.to} className={`${item.icon}${primary.has(item.to) ? '' : ' secondary'}`}>
                <NavLink to={item.to} aria-label={item.label}>
                  <NavIcon name={item.icon} />
                  <span className="lbl">{item.label}</span>
                  <span className="tip" aria-hidden="true">
                    {item.label}
                  </span>
                </NavLink>
              </li>
            ))}
          </Fragment>
        ))}
        {/* Phone only: the rest of the destinations live on their own screen. */}
        <li className="more">
          <Link to={MORE_PATH} aria-label="More" aria-current={isMorePath(pathname, primary) ? 'page' : undefined}>
            <NavIcon name="more" />
            <span className="lbl">More</span>
          </Link>
        </li>
      </ul>
    </nav>
  )
}
