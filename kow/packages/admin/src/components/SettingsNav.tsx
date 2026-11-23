import { ChevronIcon, Collapse } from '@kow/shared'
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
  /** The settings tabs, one route each (`<settings>/<id>`). With none, Settings is a plain link. */
  tabs: SubTab[]
}

/** What a page lists under its side rail item while you are on it: its own tabs, then Settings. Settings opens the
    settings view, and its tabs unfold under it while the view is open. Library, Requests, Releases and Download use
    it. */
export function SettingsNav({ page, views = [], settings, tabs }: SettingsNavProps) {
  const { pathname, search } = useLocation()
  const current = new URLSearchParams(search).get('tab')
  const onPage = pathname === page
  const inSettings = pathname === settings || pathname.startsWith(`${settings}/`)
  const viewOn = (id: string, index: number) => onPage && (current === id || (index === 0 && !views.some((v) => v.id === current)))
  return (
    <ul className="lib-sub">
      {views.length > 1 && views.map((view, index) => (
        <li key={view.id}>
          <Link className="lib-sub-link" to={`${page}?tab=${view.id}`} aria-current={viewOn(view.id, index) ? 'page' : undefined}>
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
