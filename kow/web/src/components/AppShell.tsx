import { Outlet, useLocation } from 'react-router'
import { GlobalSearchProvider } from '../hooks/useGlobalSearch'
import { useSidebar } from '../hooks/useSidebar'
import { ToastProvider } from '../hooks/useToast'
import { Backdrop } from './Backdrop'
import { Header } from './Header'
import { Sidebar } from './Sidebar'
import './AppShell.css'

export function AppShell() {
  const sidebar = useSidebar()
  const { pathname } = useLocation()
  return (
    <GlobalSearchProvider>
      <ToastProvider>
        <Backdrop />
        <div className={`app${sidebar.animate ? ' anim' : ''}`} data-rail={sidebar.open ? 'open' : 'closed'}>
          <Header navOpen={sidebar.open} onToggleNav={sidebar.toggle} />
          <Sidebar />
          <main className="canvas">
            {/* keyed by route so each page fades in instead of switching abruptly */}
            <div className="page" key={pathname}>
              <Outlet />
            </div>
          </main>
        </div>
      </ToastProvider>
    </GlobalSearchProvider>
  )
}
