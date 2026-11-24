import { useEffect, useMemo, type ReactNode } from 'react'
import { useNavigate as useAppNavigate } from 'react-router'
import { AccountMenu, NavIcon, Shell, ToastProvider, originLabel, originPath, originTarget, goToOrigin, slideTo, type ShellItem } from '@kow/shared'
import { useRequests } from '../api/acquisition'
import { useIssueSummary } from '../api/diagnostics'
import { GlobalSearchProvider } from '../hooks/useGlobalSearch'
import { useNavPrimary } from '../hooks/useNavPrimary'
import { adminPath, useLocation, useNavigate } from '../router'
import { useHeaderSearch } from './Header'
import { LibrarySettingsNav } from './LibrarySettingsNav'
import { SettingsNav } from './SettingsNav'
import {
  DOWNLOAD_PATH, DOWNLOAD_SETTINGS, DOWNLOAD_TABS, DOWNLOAD_VIEWS, JOBS_PATH, JOBS_SETTINGS, REQUEST_VIEWS, LIBRARY_PATH, LIBRARY_SETTINGS, MORE_PATH, NAV_GROUPS, RELEASE_TABS, RELEASES_PATH,
  RELEASES_SETTINGS, REQUESTS_PATH, REQUESTS_SETTINGS,
} from './navItems'

/** The pages that list their settings tabs under them in the side rail, and those tabs. */
const SUB_NAVS: { page: string; sub: () => ReactNode }[] = [
  { page: LIBRARY_PATH, sub: () => <LibrarySettingsNav /> },
  { page: REQUESTS_PATH, sub: () => <SettingsNav page={REQUESTS_PATH} views={REQUEST_VIEWS} settings={REQUESTS_SETTINGS} tabs={[]} /> },
  { page: RELEASES_PATH, sub: () => <SettingsNav page={RELEASES_PATH} settings={RELEASES_SETTINGS} tabs={RELEASE_TABS} /> },
  { page: DOWNLOAD_PATH, sub: () => <SettingsNav page={DOWNLOAD_PATH} views={DOWNLOAD_VIEWS} settings={DOWNLOAD_SETTINGS} tabs={DOWNLOAD_TABS} /> },
  { page: JOBS_PATH, sub: () => <SettingsNav page={JOBS_PATH} settings={JOBS_SETTINGS} tabs={[]} /> },
]

const isIn = (pathname: string, page: string) => pathname === page || pathname.startsWith(`${page}/`)

/** The destinations. Pages with their own settings unfold their subnavigation while you are on them, and
    fold them when you leave. */
const groupsFor = (pathname: string, openIssues: number, waitingRequests: number): ShellItem[][] =>
  NAV_GROUPS.map((group) =>
    group.map((item) => ({
      to: adminPath(item.to),
      label: item.label,
      icon: <NavIcon name={item.icon} />,
      ...(item.badge === 'issues' && openIssues > 0 && {
        badge: openIssues,
        badgeLabel: `${openIssues} open`,
      }),
      ...(item.badge === 'requests' && waitingRequests > 0 && {
        badge: waitingRequests,
        badgeLabel: `${waitingRequests} waiting`,
      }),
      ...SUB_NAVS.filter((nav) => nav.page === item.to).map((nav) => ({
        sub: nav.sub(),
        folded: !isIn(pathname, nav.page),
        leaveSub: true,
      }))[0],
    })),
  )
const MORE = adminPath(MORE_PATH)
/** A settings view's tabs are routes, but one page: moving between them slides the tab strip's capsule instead of remounting. */
const settingsPrefixes = [LIBRARY_SETTINGS, RELEASES_SETTINGS, DOWNLOAD_SETTINGS].map(adminPath)
/** Pages that share one tab strip, one route per tab (History and Blocklist): kept as one page for the same reason. */
const tabGroups = [DOWNLOAD_VIEWS.map((view) => adminPath(`${DOWNLOAD_PATH}/${view.id}`))]
const pageKey = (pathname: string) =>
  settingsPrefixes.find((prefix) => pathname.startsWith(`${prefix}/`)) ?? tabGroups.find((group) => group.includes(pathname))?.[0] ?? pathname

function Frame() {
  const primary = useNavPrimary()
  const navigate = useNavigate()
  const appNavigate = useAppNavigate() // outside the portal: Home, search, browse and preferences belong to the app
  const search = useHeaderSearch()
  const { pathname } = useLocation()
  // Only which page you are on matters for the folds, not which of its routes.
  const section = SUB_NAVS.find((nav) => isIn(pathname, nav.page))?.page ?? ''
  // The badge is the only sign of a new issue: asked about every minute and again on each page change.
  const issues = useIssueSummary()
  const { refetch: refetchIssues } = issues
  useEffect(() => { void refetchIssues() }, [pathname, refetchIssues])
  const openIssues = issues.data?.open ?? 0
  // Requests that wait for approval; the list is asked for every 30 seconds.
  const waitingRequests = (useRequests().data?.items ?? []).filter((r) => r.state === 'pending').length
  const groups = useMemo(() => groupsFor(section, openIssues, waitingRequests), [section, openIssues, waitingRequests])
  const adminPrimary = useMemo(() => new Set([...primary].map(adminPath)), [primary])
  return (
    <Shell
      groups={groups}
      exit={{ href: `#${originPath()}`, label: originLabel(), onSelect: (source) => {
        const target = originTarget()
        if (source === 'keyboard') void goToOrigin(appNavigate, target)
        else void slideTo(appNavigate, target, 'fade')
      } }}
      exitOnEscape
      pageKey={pageKey}
      brandHref="#/"
      brandLabel={originLabel()}
      barClassName={search.searching ? 'searching' : undefined}
      primary={adminPrimary}
      morePath={MORE}
      middle={search.middle}
      actions={search.actions}
      account={
        <AccountMenu
          navigate={appNavigate}
          onSettings={() => navigate('/dashboard')}
        />
      }
    />
  )
}

export function SystemShell() {
  return (
    <GlobalSearchProvider>
      <ToastProvider>
        <Frame />
      </ToastProvider>
    </GlobalSearchProvider>
  )
}
