import type { ReactNode } from 'react'
import { useLocation } from 'react-router'
import { Backdrop } from '@kow/shared'
import { ChromeProvider } from './home/chrome'
import { tokensChrome } from './home/TokensChrome'
import { TopBar } from './home/HomePage'

/** The client's browse frame: the same top bar as Home (Home, Browse, Search, shortcuts), with the page under it.
    Search results, a discovered title and the library pages all sit in it. */
export function AppShell({ children }: { children: ReactNode }) {
  const { pathname } = useLocation()
  const current = pathname.startsWith('/library') ? 'browse' : pathname.startsWith('/search') ? 'search' : null
  return (
    <ChromeProvider value={tokensChrome}>
      <Backdrop />
      <div className="hm" data-skin={tokensChrome.skin}>
        <TopBar current={current} />
        <main>{children}</main>
      </div>
    </ChromeProvider>
  )
}
