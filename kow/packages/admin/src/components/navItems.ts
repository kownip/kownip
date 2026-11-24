import type { ComponentType } from 'react'
import {
  JobsIcon,
  BlocklistIcon, CardsIcon, DownloadIcon, HistoryIcon, LibrariesIcon, RequestsIcon, SettingsIcon, LayersIcon, RadarIcon, RosetteIcon, RulerIcon, ServerIcon, type IconProps, type NavIconName,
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

/** The names of NAV_GROUPS, in order: the headings of the phone's More screen. A group without a name here is "More pages". */
export const NAV_GROUP_LABELS: string[] = ['Media', 'Server', 'Diagnostics']

/** The four destinations in the tab bar above 760px (the 761 to 860px rail); everything else is reached from the More
    screen. */
export const DEFAULT_PRIMARY: string[] = ['/dashboard', '/library', '/requests', '/download']

/** The admin destinations in the tab bar at 760px and below: Dashboard only, then More. Everything else is reached from
    the More screen; the phone top bar's mark goes back to the app. */
export const PHONE_PRIMARY: string[] = ['/dashboard']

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

/** A page of a section, for the phone: its name, icon and route. `settings` marks the section's settings view, which a
    phone opens from a gear on the title row instead of listing it with the others. */
export interface SubPage { label: string; icon: ComponentType<IconProps>; to: string; settings?: boolean }

/** The sections that have pages of their own, by section path. A phone lists the pages without `settings` in a selector
    under the title, and puts the `settings` one behind the gear (SectionNav.tsx). */
export const SECTION_PAGES: Record<string, SubPage[]> = {
  [JOBS_PATH]: [{ label: 'Jobs', icon: JobsIcon, to: JOBS_PATH }, { label: 'Jobs settings', icon: SettingsIcon, to: JOBS_SETTINGS, settings: true }],
  [LIBRARY_PATH]: [{ label: 'Libraries', icon: LibrariesIcon, to: LIBRARY_PATH }, { label: 'Library settings', icon: SettingsIcon, to: LIBRARY_SETTINGS, settings: true }],
  [REQUESTS_PATH]: [
    { label: 'Waiting', icon: RequestsIcon, to: REQUESTS_PATH },
    ...REQUEST_VIEWS.map((v) => ({ label: v.label, icon: v.icon ?? CardsIcon, to: `${REQUESTS_PATH}/${v.id}` })),
    { label: 'Requests settings', icon: SettingsIcon, to: REQUESTS_SETTINGS, settings: true },
  ],
  [RELEASES_PATH]: [{ label: 'Releases settings', icon: SettingsIcon, to: RELEASES_SETTINGS, settings: true }],
  [DOWNLOAD_PATH]: [
    { label: 'Queue', icon: DownloadIcon, to: DOWNLOAD_PATH },
    ...DOWNLOAD_VIEWS.map((v) => ({ label: v.label, icon: v.icon ?? HistoryIcon, to: `${DOWNLOAD_PATH}/${v.id}` })),
    { label: 'Download settings', icon: SettingsIcon, to: DOWNLOAD_SETTINGS, settings: true },
  ],
}
