import { type NavIconName } from '@kow/shared'

export interface NavItem {
  icon: NavIconName
  label: string
  to: string
}

/** Every destination, in the groups the desktop rail separates with a divider. A new page is added
    here once: it appears in the rail and on the phone's More screen without touching the tab bar. */
export const NAV_GROUPS: NavItem[][] = [
  [
    { icon: 'dashboard', label: 'Dashboard', to: '/dashboard' },
    { icon: 'libraries', label: 'Libraries', to: '/libraries' },
    { icon: 'jobs', label: 'Jobs', to: '/jobs' },
    { icon: 'inspector', label: 'Inspector', to: '/inspector' },
  ],
  [
    { icon: 'policy', label: 'Policy', to: '/policy' },
    { icon: 'acquisition', label: 'Acquisition', to: '/acquisition' },
    { icon: 'users', label: 'Users', to: '/users' },
    { icon: 'settings', label: 'Settings', to: '/settings' },
  ],
  [
    { icon: 'logs', label: 'Logs', to: '/logs' },
    { icon: 'apidocs', label: 'API docs', to: '/api-docs' },
  ],
]

/** The four destinations in the phone tab bar by default; everything else is reached from the More
    screen. */
export const DEFAULT_PRIMARY: string[] = ['/dashboard', '/libraries', '/inspector', '/acquisition']

export const MORE_PATH = '/more'

/** True when the current page is reached through More rather than a tab. */
export const isMorePath = (pathname: string, primary: ReadonlySet<string>) =>
  pathname === MORE_PATH ||
  NAV_GROUPS.flat().some(
    (item) => !primary.has(item.to) && (pathname === item.to || pathname.startsWith(`${item.to}/`)),
  )
