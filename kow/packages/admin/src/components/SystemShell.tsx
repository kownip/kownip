import { useMemo } from 'react'
import { useNavigate as useAppNavigate } from 'react-router'
import { AccountMenu, NavIcon, Shell, ToastProvider, originLabel, originPath, originTarget, goToOrigin, slideTo, type ShellItem } from '@kow/shared'
import { GlobalSearchProvider } from '../hooks/useGlobalSearch'
import { useNavPrimary } from '../hooks/useNavPrimary'
import { adminPath, useLocation, useNavigate } from '../router'
import { useHeaderSearch } from './Header'
import { LibrarySettingsNav } from './LibrarySettingsNav'
import { LIBRARY_PATH, LIBRARY_SETTINGS, MORE_PATH, NAV_GROUPS } from './navItems'

/** The destinations. Library unfolds its settings tabs while you are on it, and folds them when you leave. */
const groupsFor = (inLibrary: boolean): ShellItem[][] =>
  NAV_GROUPS.map((group) =>
    group.map((item) => ({
      to: adminPath(item.to),
      label: item.label,
      icon: <NavIcon name={item.icon} />,
      ...(item.to === LIBRARY_PATH && {
        sub: <LibrarySettingsNav />,
        folded: !inLibrary,
        leaveSub: true,
      }),
    })),
  )
const MORE = adminPath(MORE_PATH)
/** The Library settings tabs are routes, but one page: moving between them slides the panel instead of remounting. */
const settingsPrefix = adminPath(LIBRARY_SETTINGS)
const pageKey = (pathname: string) => (pathname.startsWith(`${settingsPrefix}/`) ? settingsPrefix : pathname)

function Frame() {
  const primary = useNavPrimary()
  const navigate = useNavigate()
  const appNavigate = useAppNavigate() // outside the portal: Home, search, browse and preferences belong to the app
  const search = useHeaderSearch()
  const { pathname } = useLocation()
  const inLibrary = pathname === LIBRARY_PATH || pathname.startsWith(`${LIBRARY_PATH}/`)
  const groups = useMemo(() => groupsFor(inLibrary), [inLibrary])
  const adminPrimary = useMemo(() => new Set([...primary].map(adminPath)), [primary])
  return (
    <Shell
      groups={groups}
      exit={{ href: `#${originPath()}`, label: originLabel(), onSelect: (source) => {
        const target = originTarget()
        if (source === 'keyboard') void goToOrigin(appNavigate, target)
        else void slideTo(appNavigate, target, 'back')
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
