import { createContext, useContext, useEffect, type ReactNode } from 'react'
import { Outlet, useLocation, useNavigate } from 'react-router'
import { AccountMenu, BrowseIcon, SearchIcon, SettingsIcon, Shell, ShortcutsIcon, UserIcon, slideTo, useAuth } from '@kow/shared'
import { loadAdmin } from './adminChunk'
import { ChromeProvider } from './home/chrome'
import { tokensChrome } from './home/TokensChrome'
import { TopNav } from './home/HomePage'
import { LoungeWidget } from './lounge/LoungeWidget'
import { LibraryTree } from './libraries/LibraryTree'
import { PhoneChrome } from './phone/PhoneChrome'

/** The client's browse frame: the left side rail (Back to home, then Search, Browse with its libraries underneath and
    Shortcuts, and below a divider Preferences and System) under the same top nav as Home. Search results, a discovered
    title, the library pages and Shortcuts all sit in it. The account menu lists the same items. */
/** The header the admin portal gets through `ShellBar`: the same top nav (Home, Browse, Search, Shortcuts; `/` opens
    Search) and the same Lounge button as the app. No item is marked as the current page. */
export const SYSTEM_BAR = {
  middle: <ChromeProvider value={tokensChrome}><TopNav current={null} /></ChromeProvider>,
  actions: <LoungeWidget />,
}

export function AppShell({ children }: { children: ReactNode }) {
  // Inside the layout route the frame is already there and stays mounted from page to page: only the page changes.
  return useContext(InFrame) ? <>{children}</> : <AppFrame>{children}</AppFrame>
}

const InFrame = createContext(false)

/** The route that keeps the frame mounted across Search, Browse, a library and Shortcuts, so moving between them does
    not rebuild the header and side rail (which flickered). The pages still wrap themselves in `AppShell`, which then
    does nothing. */
export function AppLayout() {
  return <AppFrame><Outlet /></AppFrame>
}

function AppFrame({ children }: { children: ReactNode }) {
  const navigate = useNavigate()
  const { pathname } = useLocation()
  // Browse's libraries show while Browse is where you are (its list or a library) and fold away on Search.
  const browsing = pathname.startsWith('/library')
  const current = browsing ? 'browse' : pathname.startsWith('/search') ? 'search' : null
  const { state } = useAuth()
  const admin = state.status === 'signedIn' && state.user.is_admin
  // Fetch the system chunk while the page is idle, so the swipe into System never waits on the network.
  useEffect(() => {
    if (!admin) return
    const id = window.setTimeout(() => void loadAdmin().catch(() => undefined), 400)
    return () => window.clearTimeout(id)
  }, [admin])
  // Only an admin sees System; it slides over, and the system chunk is fetched first.
  const openSystem = () => void slideTo(navigate, '/admin/dashboard', 'fade', loadAdmin)
  return (
    <ChromeProvider value={tokensChrome}>
      <Shell
        groups={[
          [
            { to: '/search', label: 'Search', icon: <SearchIcon /> },
            { to: '/library', label: 'Library', icon: <BrowseIcon />, sub: <LibraryTree />, folded: !browsing },
            { to: '/shortcuts', label: 'Shortcuts', icon: <ShortcutsIcon /> },
          ],
          [
            { to: '/preferences', label: 'Preferences', icon: <UserIcon />, onSelect: () => void slideTo(navigate, '/preferences', 'fade') },
            ...(admin ? [{ to: '/admin/dashboard', label: 'System', icon: <SettingsIcon />, onSelect: openSystem }] : []),
          ],
        ]}
        exit={{ href: '#/', label: 'Back to Home', onSelect: () => void navigate('/') }}
        exitOnEscape
        brandHref="#/"
        brandLabel="Back to Home"
        middle={<TopNav current={current} />}
        actions={<LoungeWidget />}
        phone={(hidden) => <PhoneChrome hidden={hidden} onBack={pathname.startsWith('/library/') ? () => void slideTo(navigate, '/library', 'fade') : undefined} />}
        account={<AccountMenu navigate={(to) => void slideTo(navigate, to, 'fade')} onSettings={admin ? openSystem : undefined} />}
      >
        <InFrame.Provider value>{children}</InFrame.Provider>
      </Shell>
    </ChromeProvider>
  )
}
