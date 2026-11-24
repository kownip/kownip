import { useEffect, useMemo, useState, type ReactNode } from 'react'
import { useNavigate as useAppNavigate } from 'react-router'
import { AccountMenu, NavIcon, PhoneTopBar, Shell, usePhoneLayout, ToastProvider, originLabel, originPath, originTarget, goToOrigin, slideTo, type ShellItem } from '@kow/shared'
import { useRequests } from '../api/acquisition'
import { useIssueSummary } from '../api/diagnostics'
import { GlobalSearchProvider } from '../hooks/useGlobalSearch'
import { useNavPrimary } from '../hooks/useNavPrimary'
import { adminPath, useLocation, useNavigate } from '../router'
import { useHeaderSearch } from './Header'
import { DownloadsButton } from './DownloadsButton'
import { LibrarySettingsNav } from './LibrarySettingsNav'
import { SettingsNav } from './SettingsNav'
import {
  DOWNLOAD_PATH, DOWNLOAD_SETTINGS, DOWNLOAD_TABS, DOWNLOAD_VIEWS, JOBS_PATH, JOBS_SETTINGS, REQUEST_VIEWS, LIBRARY_PATH, LIBRARY_SETTINGS, MORE_PATH, NAV_GROUPS, RELEASE_TABS, RELEASES_PATH, isMorePath,
  RELEASES_SETTINGS, REQUESTS_PATH, REQUESTS_SETTINGS, SECTION_PAGES, type NavItem,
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
  const navPrimary = useNavPrimary()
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
  // The phone's middle tab: the last page opened from More (Dashboard, <that page>, More). It lives as long as this shell,
  // so leaving the portal clears it, and moving to another More page replaces it.
  // Above 760px there is no middle tab: the rail is the four defaults and More.
  const phone = usePhoneLayout()
  const opened = phone ? NAV_GROUPS.flat().find((item) => !navPrimary.has(item.to) && isIn(pathname, item.to)) : undefined
  const [middle, setMiddle] = useState<NavItem | undefined>(opened)
  if (opened && opened.to !== middle?.to) setMiddle(opened)
  const primary = useMemo(() => (phone && middle ? new Set([...navPrimary, middle.to]) : navPrimary), [phone, navPrimary, middle])
  const adminPrimary = useMemo(() => new Set([...primary].map(adminPath)), [primary])
  // At 760px and below the header is the app's phone top bar (the mark leaves for the app's Home). A page opened from
  // More gets a Back button to More there.
  const fromMore = pathname !== MORE_PATH && isMorePath(pathname, primary)
  // Inside the middle tab's page (a job of Jobs), Back goes up to the page itself; on its root the mark shows.
  // A page the section lists itself (its settings, a view) has the selector and the gear instead, so no Back.
  const ownPage = !!middle && (SECTION_PAGES[middle.to] ?? []).some((page) => page.to !== middle.to && isIn(pathname, page.to))
  const upTo = phone && middle && pathname.startsWith(`${middle.to}/`) && !ownPage ? middle : undefined
  const back = fromMore ? { label: 'Back to More', go: () => navigate(MORE_PATH) } : upTo ? { label: `Back to ${upTo.label}`, go: () => navigate(upTo.to) } : undefined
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
      phoneBar={(hidden) => phone && <PhoneTopBar hidden={hidden} onBack={back?.go} backLabel={back?.label} actions={<DownloadsButton />} />}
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
