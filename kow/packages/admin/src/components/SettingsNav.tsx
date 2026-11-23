import { ChevronIcon, Collapse } from '@kow/shared'
import { Link, NavLink, useLocation } from '../router'
import './LibrarySettingsNav.css'

interface SubTab { id: string; label: string }

interface SettingsNavProps {
  /** The page (`/download`). */
  page: string
  /** The page's own tabs, kept in `?tab=`. The first is the page itself (the side rail item opens it), so only the
      others are listed. */
  views?: SubTab[]
  /** The settings view (`/download/settings`). */
  settings: string
  /** The settings tabs, one route each (`<settings>/<id>`). With none, Settings is a plain link. */
  tabs: SubTab[]
}

/** What a page lists under its side rail item while you are on it: its other tabs (the first tab is the page itself),
    then Settings. Settings opens the settings view, and its tabs unfold under it while the view is open. Library,
    Requests, Releases and Download use it. */
export function SettingsNav({ page, views = [], settings, tabs }: SettingsNavProps) {
  const { pathname, search } = useLocation()
  const current = new URLSearchParams(search).get('tab')
  const onPage = pathname === page
  const inSettings = pathname === settings || pathname.startsWith(`${settings}/`)
  const viewOn = (id: string) => onPage && current === id
  return (
    <ul className="lib-sub">
      {views.slice(1).map((view) => (
        <li key={view.id}>
          <Link className="lib-sub-link" to={`${page}?tab=${view.id}`} aria-current={viewOn(view.id) ? 'page' : undefined}>
            {view.label}
          </Link>
        </li>
      ))}
      {tabs.length > 0 ? (
        <li>
          <Link className="lib-sub-link lib-sub-fold" to={`${settings}/${tabs[0]!.id}`} aria-expanded={inSettings}>
            <ChevronIcon />
            Settings
          </Link>
          <Collapse open={inSettings}>
            <ul className="lib-sub-tabs" aria-label="Settings">
              {tabs.map((tab) => (
                <li key={tab.id}>
                  <NavLink className="lib-sub-link" to={`${settings}/${tab.id}`}>{tab.label}</NavLink>
                </li>
              ))}
            </ul>
          </Collapse>
        </li>
      ) : (
        <li><NavLink className="lib-sub-link" to={settings}>Settings</NavLink></li>
      )}
    </ul>
  )
}
