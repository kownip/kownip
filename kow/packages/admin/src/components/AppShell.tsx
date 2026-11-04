import { useMemo } from 'react'
import { useNavigate as useAppNavigate } from 'react-router'
import { AccountMenu, Backdrop, NavIcon, Shell, ToastProvider, slideTo, type ShellItem } from '@kow/shared'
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
  const appNavigate = useAppNavigate() // outside the portal: the user preferences page belongs to the app
  const search = useHeaderSearch()
  const adminPrimary = useMemo(() => new Set([...primary].map(adminPath)), [primary])
  return (
    <Shell
      groups={GROUPS}
      exit={{ href: '#/preferences', label: 'Back to Preferences', onSelect: () => void slideTo(appNavigate, '/preferences', 'back') }}
      brandHref="#/"
      brandLabel="Back to app"
      barClassName={search.searching ? 'searching' : undefined}
      primary={adminPrimary}
      morePath={MORE}
      middle={search.middle}
      actions={search.actions}
      account={
        <AccountMenu
          onPreferences={() => appNavigate('/preferences')}
          onKeyboard={() => appNavigate('/preferences/keyboard')}
          onSettings={() => navigate('/dashboard')}
        />
      }
    />
  )
}

export function AppShell() {
  return (
    <GlobalSearchProvider>
      <ToastProvider>
        <Backdrop />
        <Frame />
      </ToastProvider>
    </GlobalSearchProvider>
  )
}
