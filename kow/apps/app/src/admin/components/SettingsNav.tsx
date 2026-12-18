import type { ComponentType, MouseEvent } from 'react'
import { ChevronIcon, Collapse, SlidersIcon, type IconProps } from '@kow/shared'
import { Link, NavLink, useLocation } from '../router'
import './LibrarySettingsNav.css'

/** A count after the label (Issues' open issues); nothing shows at 0. `badgeLabel` names it for screen readers. */
interface SubTab { id: string; label: string; icon?: ComponentType<IconProps>; badge?: number; badgeLabel?: string }

interface SettingsNavProps {
  /** The page (`/download`). */
  page: string
  /** The page's other pages, one route each (`<page>/<id>`). The page itself is what the side rail item opens. */
  views?: SubTab[]
  /** The settings view (`/requests/settings`). Without it, the page has no Settings item. */
  settings?: string
  /** The settings tabs, one route each (`<settings>/<id>`). With none, Settings is a plain link. */
  tabs?: SubTab[]
}

/** A clicked link keeps no hover box until the pointer leaves it, so the hover box does not sit beside the capsule that
    glides to the new item (the side rail's own items do the same). */
function picked(event: MouseEvent<HTMLAnchorElement>) {
  const link = event.currentTarget
  link.setAttribute('data-picked', '')
  link.addEventListener('pointerleave', () => link.removeAttribute('data-picked'), { once: true })
}

/** What a page lists under its side rail item while you are on it: its other pages, then Settings. Settings opens the settings view, and its tabs unfold under it while the view is open. Settings pressed in the settings view
    goes back to the page, as the settings button in the title row does. Library,
    Requests, Playback, Downloads, Security and Jobs use it. Downloads has no settings yet; Security's tabs are its pages. */
export function SettingsNav({ page, views = [], settings, tabs = [] }: SettingsNavProps) {
  const { pathname } = useLocation()
  const inSettings = settings !== undefined && (pathname === settings || pathname.startsWith(`${settings}/`))
  return (
    <ul className="lib-sub">
      {views.map((view) => (
        <li key={view.id}>
          <NavLink className="lib-sub-link" to={`${page}/${view.id}`} onClick={picked} aria-label={view.badge ? `${view.label}, ${view.badgeLabel ?? view.badge}` : undefined}>
            {view.icon && <view.icon className="lib-sub-icon" />}
            {view.label}
            {view.badge ? <span className="lib-sub-badge" aria-hidden="true">{view.badge > 99 ? '99+' : view.badge}</span> : null}
          </NavLink>
        </li>
      ))}
      {settings === undefined ? null : tabs.length > 0 ? (
        <li>
          <Link className="lib-sub-link lib-sub-fold" to={inSettings ? page : `${settings}/${tabs[0]!.id}`} aria-expanded={inSettings} onClick={picked}>
            <SlidersIcon className="lib-sub-icon" />
            Settings
            <ChevronIcon className="lib-sub-chevron" />
          </Link>
          <Collapse open={inSettings}>
            <ul className="lib-sub-tabs" aria-label="Settings">
              {tabs.map((tab) => (
                <li key={tab.id}>
                  <NavLink className="lib-sub-link" to={`${settings}/${tab.id}`} onClick={picked}>
                    {tab.icon && <tab.icon className="lib-sub-icon" />}
                    {tab.label}
                  </NavLink>
                </li>
              ))}
            </ul>
          </Collapse>
        </li>
      ) : (
        <li>
          <NavLink className="lib-sub-link" to={settings} onClick={picked}>
            <SlidersIcon className="lib-sub-icon" />
            Settings
          </NavLink>
        </li>
      )}
    </ul>
  )
}
