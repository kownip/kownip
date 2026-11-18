import { useMemo } from 'react'
import { useNavigate as useAppNavigate } from 'react-router'
import { AccountMenu, NavIcon, Shell, ToastProvider, originLabel, originPath, originTarget, goToOrigin, slideTo, type ShellItem } from '@kow/shared'
import { GlobalSearchProvider } from '../hooks/useGlobalSearch'
import { useNavPrimary } from '../hooks/useNavPrimary'
import { adminPath, useNavigate } from '../router'
import { useHeaderSearch } from './Header'
import { MORE_PATH, NAV_GROUPS } from './navItems'

const GROUPS: ShellItem[][] = NAV_GROUPS.map((group) =>
  group.map((item) => ({ to: adminPath(item.to), label: item.label, icon: <NavIcon name={item.icon} /> })),
)
const MORE = adminPath(MORE_PATH)

function Frame() {
  const primary = useNavPrimary()
  const navigate = useNavigate()
  const appNavigate = useAppNavigate() // outside the portal: Home, search, browse and preferences belong to the app
  const search = useHeaderSearch()
  const adminPrimary = useMemo(() => new Set([...primary].map(adminPath)), [primary])
  return (
    <Shell
      groups={GROUPS}
      exit={{ href: `#${originPath()}`, label: originLabel(), onSelect: (source) => {
        const target = originTarget()
        if (source === 'keyboard') void goToOrigin(appNavigate, target)
        else void slideTo(appNavigate, target, 'back')
      } }}
      exitOnEscape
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
