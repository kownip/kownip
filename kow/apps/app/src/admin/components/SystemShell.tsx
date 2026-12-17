import { useEffect, useMemo, type ReactNode } from 'react'
import { useNavigate as useAppNavigate } from 'react-router'
import { AccountMenu, NavIcon, PhoneTopBar, Shell, usePhoneLayout, ToastProvider, originLabel, originPath, originTarget, goToOrigin, slideTo, useAcquisition, type ShellItem } from '@kow/shared'
import { PENDING_REQUESTS, useRequests } from '../api/queries/requests'
import { useIssueSummary } from '../api/queries/issues'
import { useBuiltinClientOn } from '../api/queries/downloader'
import { useSignInApprovals } from '../api/queries/signInProviders'
import { useNavPrimary } from '../hooks/useNavPrimary'
import { adminPath, stripAdminBase, useLocation, useNavigate } from '../router'
import { DownloadsButton } from './DownloadsButton'
import { RestartPrompt } from './RestartPrompt'
import { MORE_SYSTEM } from '../../phone/MorePage'
import { PhoneBarButtons, PhoneTabs } from '../../phone/PhoneChrome'
import { LibrarySettingsNav } from './LibrarySettingsNav'
import { PlaybackSettingsNav } from './PlaybackSettingsNav'
import { SettingsNav } from './SettingsNav'
import {
  APPS_PATH, APPS_VIEWS, DOWNLOAD_PATH, DOWNLOAD_VIEWS, whenBuiltin, JOBS_PATH, JOBS_SETTINGS, SEGMENTS_PATH, LIBRARY_PATH, LIBRARY_SETTINGS, MORE_PATH, navGroups, PLAYBACK_PATH, RELEASE_VIEWS, RELEASES_PATH,
  REQUESTS_PATH, REQUESTS_SETTINGS, SECTION_PAGES, type NavItem,
} from './navItems'

/** The Download pages in the side rail: Downloader is listed while a built-in client is on, or while it is the open page. */
function DownloadNav() {
  const { on } = useBuiltinClientOn()
  const { pathname } = useLocation()
  return <SettingsNav page={DOWNLOAD_PATH} views={whenBuiltin(DOWNLOAD_VIEWS, on || isIn(pathname, `${DOWNLOAD_PATH}/downloader`))} />
}

/** The pages that list their other pages and settings under them in the side rail. */
const SUB_NAVS: { page: string; sub: () => ReactNode }[] = [
  { page: LIBRARY_PATH, sub: () => <LibrarySettingsNav /> },
  { page: REQUESTS_PATH, sub: () => <SettingsNav page={REQUESTS_PATH} settings={REQUESTS_SETTINGS} /> },
  { page: RELEASES_PATH, sub: () => <SettingsNav page={RELEASES_PATH} views={RELEASE_VIEWS} /> },
  { page: DOWNLOAD_PATH, sub: () => <DownloadNav /> },
  { page: APPS_PATH, sub: () => <SettingsNav page={APPS_PATH} views={APPS_VIEWS} /> },
  { page: JOBS_PATH, sub: () => <SettingsNav page={JOBS_PATH} settings={JOBS_SETTINGS} /> },
  { page: PLAYBACK_PATH, sub: () => <PlaybackSettingsNav /> },
]

const isIn = (pathname: string, page: string) => pathname === page || pathname.startsWith(`${page}/`)

/** The destinations. Pages with their own settings unfold their subnavigation while you are on them, and
    fold them when you leave. */
const groupsFor = (nav: NavItem[][], pathname: string, openIssues: number, waitingRequests: number, waitingAccounts: number): ShellItem[][] =>
  nav.map((group) =>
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
      ...(item.badge === 'approvals' && waitingAccounts > 0 && {
        badge: waitingAccounts,
        badgeLabel: `${waitingAccounts} waiting for approval`,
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
const settingsPrefixes = [LIBRARY_SETTINGS].map(adminPath)
/** Pages that share one tab strip, one route per tab (History, Blocklist, Indexers, Clients and Downloader; Profiles,
    Formats and Sizes): kept as one page for the same reason. */
const tabGroups = [
  DOWNLOAD_VIEWS.map((view) => adminPath(`${DOWNLOAD_PATH}/${view.id}`)),
  RELEASE_VIEWS.map((view) => adminPath(`${RELEASES_PATH}/${view.id}`)),
]
/** The pages under the Segments tab (a series, a title, a file) are pages of their own, not tabs. */
const inSegments = (pathname: string) => pathname.startsWith(`${SEGMENTS_PATH}/`)
const pageKey = (pathname: string) =>
  inSegments(stripAdminBase(pathname)) ? pathname : settingsPrefixes.find((prefix) => pathname.startsWith(`${prefix}/`)) ?? tabGroups.find((group) => group.includes(pathname))?.[0] ?? pathname

function Frame() {
  const navPrimary = useNavPrimary()
  const navigate = useNavigate()
  const appNavigate = useAppNavigate() // outside the portal: Home, search, browse and preferences belong to the app
  const { pathname } = useLocation()
  const acquisition = useAcquisition()
  const nav = useMemo(() => navGroups(acquisition), [acquisition])
  // Only which page you are on matters for the folds, not which of its routes.
  const section = SUB_NAVS.find((sub) => isIn(pathname, sub.page))?.page ?? ''
  // The badge is the only sign of a new issue: asked about every minute and again on each page change.
  const issues = useIssueSummary()
  const { refetch: refetchIssues } = issues
  useEffect(() => { void refetchIssues() }, [pathname, refetchIssues])
  const openIssues = issues.data?.open ?? 0
  // How many requests wait for approval: the Requests page's first section shares this query, asked for every 30 seconds.
  const waitingRequests = useRequests(PENDING_REQUESTS, acquisition).data?.total ?? 0
  // How many accounts wait for approval after an outside sign-in: the Users page's panel shares this query (30 s).
  const waitingAccounts = useSignInApprovals().data?.length ?? 0
  const groups = useMemo(() => groupsFor(nav, section, openIssues, waitingRequests, waitingAccounts), [nav, section, openIssues, waitingRequests, waitingAccounts])
  const adminPrimary = useMemo(() => new Set([...navPrimary].map(adminPath)), [navPrimary])
  // At 760px and below the portal wears the app's phone chrome: the top bar and the app's tab strip (Home, Library),
  // with no tab current. The System pages are one step in from More → System (`#/more/system`): on a page itself (or one of
  // its own views or settings) Back goes to that list; deeper in (a job of Jobs, a file under Segments) Back goes up to the page.
  const phone = usePhoneLayout()
  const page = nav.flat().find((item) => isIn(pathname, item.to))
  const ownView = !!page && (pathname === page.to || (SECTION_PAGES[page.to] ?? []).some((p) => p.to !== page.to && isIn(pathname, p.to)) || tabGroups.some((group) => group.includes(adminPath(pathname))))
  const back = inSegments(pathname)
    ? { label: 'Back to Segments', go: () => navigate(SEGMENTS_PATH) }
    : page && !ownView
    ? { label: `Back to ${page.label}`, go: () => navigate(page.to) }
    : { label: 'Back to System', go: () => void appNavigate(MORE_SYSTEM) }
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
      primary={adminPrimary}
      morePath={MORE}
      // The Downloads chip takes the Watch Together chip's place; on a phone the Watch Together button follows the user's setting.
      phone={(hidden) => phone && <><PhoneTopBar hidden={hidden} onBack={back.go} backLabel={back.label} actions={<PhoneBarButtons extra={acquisition && <DownloadsButton />} />} /><PhoneTabs hidden={hidden} /></>}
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
    <ToastProvider>
      <Frame />
      <RestartPrompt />
    </ToastProvider>
  )
}
