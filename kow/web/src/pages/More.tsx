import { Fragment } from 'react'
import { Link } from 'react-router'
import { ChevronIcon, NavIcon } from '../components/icons'
import { NAV_GROUPS } from '../components/navItems'
import './More.css'
import './pages.css'

/** The phone's full destination list: every page, grouped as in the desktop rail, as plain full-width
    rows with no panes. The tab bar only has room for the primary few, so this screen is what scales
    as pages are added. */
export function More() {
  return (
    <>
      <div className="title-row">
        <h1>More</h1>
      </div>
      <nav className="more-groups" aria-label="All pages">
        {NAV_GROUPS.map((group, n) => (
          <Fragment key={n}>
            <ul className="more-list">
              {group.map((item) => (
                <li key={item.to}>
                  <Link to={item.to}>
                    <NavIcon name={item.icon} />
                    <span className="more-label">{item.label}</span>
                    <ChevronIcon />
                  </Link>
                </li>
              ))}
            </ul>
          </Fragment>
        ))}
      </nav>
    </>
  )
}
