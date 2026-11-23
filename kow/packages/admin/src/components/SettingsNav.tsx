import { Link, NavLink, useLocation } from '../router'
import './LibrarySettingsNav.css'

interface SubTab { id: string; label: string }

interface SettingsNavProps {
  /** The page (`/download`). */
  page: string
  /** The page's own tabs, kept in `?tab=`; the first is the default. Fewer than two are not listed: one view is the page. */
  views?: SubTab[]
  /** The settings view (`/download/settings`). */
  settings: string
  /** The settings tabs, one route each (`<settings>/<id>`). With none, the settings view is one Settings link. */
  tabs: SubTab[]
}

/** What a page lists under its side rail item while you are on it: its own tabs, then its settings tabs under a
    Settings heading. Library, Requests, Releases and Download use it. */
export function SettingsNav({ page, views = [], settings, tabs }: SettingsNavProps) {
  const { pathname, search } = useLocation()
  const current = new URLSearchParams(search).get('tab')
  const onPage = pathname === page
  const viewOn = (id: string, index: number) => onPage && (current === id || (index === 0 && !views.some((v) => v.id === current)))
  return (
    <div className="lib-sub">
      {views.length > 1 && (
        <ul className="lib-sub-list">
          {views.map((view, index) => (
            <li key={view.id}>
              <Link className="lib-sub-link" to={`${page}?tab=${view.id}`} aria-current={viewOn(view.id, index) ? 'page' : undefined}>
                {view.label}
              </Link>
            </li>
          ))}
        </ul>
      )}
      {tabs.length > 0 ? (
        <>
          <span className="lib-sub-head" aria-hidden="true">Settings</span>
          <ul className="lib-sub-list" aria-label="Settings">
            {tabs.map((tab) => (
              <li key={tab.id}>
                <NavLink className="lib-sub-link" to={`${settings}/${tab.id}`}>{tab.label}</NavLink>
              </li>
            ))}
          </ul>
        </>
      ) : (
        <ul className="lib-sub-list">
          <li><NavLink className="lib-sub-link" to={settings}>Settings</NavLink></li>
        </ul>
      )}
    </div>
  )
}
