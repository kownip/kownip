// The System pages (the admin portal), as data the app itself may read: the portal's side rail and the phone's
// More → System list are both built from it. Kept outside admin/ so the app can list the pages without loading the
// portal's chunk.
import type { NavIconName } from '@kow/shared'

export const JOBS_PATH = '/jobs'

export interface NavItem {
  icon: NavIconName
  label: string
  to: string
  /** A count shown on the icon. `issues` is the number of open issues; `requests` the requests that wait for
      approval; `approvals` the accounts that wait for approval after an outside sign-in. */
  badge?: 'issues' | 'requests' | 'approvals'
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
    { icon: 'users', label: 'Users', to: '/users', badge: 'approvals' },
    { icon: 'apps', label: 'Apps', to: '/apps' },
    { icon: 'playback', label: 'Playback', to: '/playback' },
    { icon: 'segments', label: 'Segments', to: '/segments' },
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

