import { useLayoutEffect, useRef } from 'react'
import { Outlet, useLocation } from 'react-router'
import { GlobalSearchProvider } from '../hooks/useGlobalSearch'
import { useHideOnScroll } from '../hooks/useHideOnScroll'
import { RailPeekContext } from '../hooks/useRailPeek'
import { useSidebar } from '../hooks/useSidebar'
import { ToastProvider } from '../hooks/useToast'
import { Backdrop } from './Backdrop'
import { Header } from './Header'
import { Sidebar } from './Sidebar'
import './AppShell.css'

export function AppShell() {
  const sidebar = useSidebar()
  const { pathname } = useLocation()
  const canvas = useRef<HTMLElement>(null)
  // Only the phone layout acts on this; wider screens keep the header where it is.
  const headerHidden = useHideOnScroll(canvas, pathname)

  // The canvas outlives route changes, so it would keep the last page's scroll position: every page
  // opens at the top instead. (Set before paint, so the old offset never shows.)
  useLayoutEffect(() => {
    if (canvas.current) canvas.current.scrollTop = 0
  }, [pathname])
  return (
    <GlobalSearchProvider>
      <ToastProvider>
        <Backdrop />
        <div className={`app${sidebar.animate ? ' anim' : ''}`} data-rail={sidebar.expanded ? 'open' : 'closed'} data-header={headerHidden ? 'hidden' : 'shown'}>
          <Header />
          <Sidebar locked={sidebar.open} onToggleLock={sidebar.toggle} onHover={sidebar.setHover} />
          <main className="canvas" ref={canvas}>
            {/* keyed by route so each page fades in instead of switching abruptly */}
            <div className="page" key={pathname}>
              <RailPeekContext.Provider value={sidebar.hover && !sidebar.open}>
                <Outlet />
              </RailPeekContext.Provider>
            </div>
          </main>
        </div>
      </ToastProvider>
    </GlobalSearchProvider>
  )
}
