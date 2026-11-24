import type { ComponentType } from 'react'
import {
  BlocklistIcon, CardsIcon, HistoryIcon, LayersIcon, RadarIcon, RosetteIcon, RulerIcon, ServerIcon, type IconProps, type NavIconName,
} from '@kow/shared'

export const JOBS_PATH = '/jobs'
export const JOBS_SETTINGS = '/jobs/settings'

export interface NavItem {
  icon: NavIconName
  label: string
  to: string
  /** A count shown on the icon. `issues` is the number of open issues; `requests` the requests that wait for
      approval. */
  badge?: 'issues' | 'requests'
}

/** Every destination, in the groups the desktop side rail separates with a divider. A new page is added
    here once: it appears in the side rail and on the phone's More screen without touching the tab bar. */
export const NAV_GROUPS: NavItem[][] = [
  [
    { icon: 'dashboard', label: 'Dashboard', to: '/dashboard' },
    { icon: 'libraries', label: 'Library', to: '/library' },
    { icon: 'requests', label: 'Requests', to: '/requests', badge: 'requests' },
    { icon: 'releases', label: 'Releases', to: '/releases' },
    { icon: 'download', label: 'Download', to: '/download' },
  ],
  [
    { icon: 'users', label: 'Users', to: '/users' },
    { icon: 'apps', label: 'Apps', to: '/apps' },
    { icon: 'playback', label: 'Playback', to: '/playback' },
    { icon: 'settings', label: 'Settings', to: '/settings' },
  ],
  [
    { icon: 'jobs', label: 'Jobs', to: JOBS_PATH },
    { icon: 'issues', label: 'Issues', to: '/issues', badge: 'issues' },
    { icon: 'logs', label: 'Logs', to: '/logs' },
    { icon: 'apidocs', label: 'Developer', to: '/developer' },
  ],
]

/** The four destinations in the phone tab bar by default; everything else is reached from the More
    screen. */
export const DEFAULT_PRIMARY: string[] = ['/dashboard', '/library', '/requests', '/download']

export const MORE_PATH = '/more'

/** True when the current page is reached through More rather than a tab. */
export const isMorePath = (pathname: string, primary: ReadonlySet<string>) =>
  pathname === MORE_PATH ||
  NAV_GROUPS.flat().some(
    (item) => !primary.has(item.to) && (pathname === item.to || pathname.startsWith(`${item.to}/`)),
  )

/** The Library page, and the settings view its gear opens. */
export const LIBRARY_PATH = '/library'
export const LIBRARY_SETTINGS = '/library/settings'

/** The pages that keep their settings behind a Settings button, as Library does. */
export const REQUESTS_PATH = '/requests'
export const REQUESTS_SETTINGS = '/requests/settings'
export const RELEASES_PATH = '/releases'
export const RELEASES_SETTINGS = '/releases/settings'
export const DOWNLOAD_PATH = '/download'
export const DOWNLOAD_SETTINGS = '/download/settings'

/** A tab of a page's settings view, or one of a page's other pages: a route under the page, with its icon in the side
    rail. */
export interface SettingsTab { id: string; label: string; icon?: ComponentType<IconProps> }

/** The Releases settings tabs (`/releases/settings/<id>`). */
export const RELEASE_TABS: SettingsTab[] = [
  { id: 'profiles', label: 'Profiles', icon: LayersIcon },
  { id: 'formats', label: 'Formats', icon: RosetteIcon },
  { id: 'sizes', label: 'Sizes', icon: RulerIcon },
]

/** The Requests page's other pages (`/requests/<id>`); the page itself lists the requests that wait. */
export const REQUEST_VIEWS: SettingsTab[] = [
  { id: 'all', label: 'All', icon: CardsIcon },
]

/** The Download page's other pages (`/download/<id>`); the page itself is the queue. */
export const DOWNLOAD_VIEWS: SettingsTab[] = [
  { id: 'history', label: 'History', icon: HistoryIcon },
  { id: 'blocklist', label: 'Blocklist', icon: BlocklistIcon },
]

/** The Download settings tabs (`/download/settings/<id>`). */
export const DOWNLOAD_TABS: SettingsTab[] = [
  { id: 'indexers', label: 'Indexers', icon: RadarIcon },
  { id: 'clients', label: 'Download clients', icon: ServerIcon },
]
