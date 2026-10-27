import { Outlet } from 'react-router'
import { GlobalSearchProvider } from '../hooks/useGlobalSearch'
import { useSidebar } from '../hooks/useSidebar'
import { ToastProvider } from '../hooks/useToast'
import { Backdrop } from './Backdrop'
import { Header } from './Header'
import { Sidebar } from './Sidebar'
import './AppShell.css'

export function AppShell() {
  const sidebar = useSidebar()
  return (
    <GlobalSearchProvider>
      <ToastProvider>
        <Backdrop />
        <div className={`app${sidebar.animate ? ' anim' : ''}`} data-rail={sidebar.open ? 'open' : 'closed'}>
          <Header navOpen={sidebar.open} onToggleNav={sidebar.toggle} />
          <Sidebar />
          <main className="canvas">
            <Outlet />
          </main>
        </div>
      </ToastProvider>
    </GlobalSearchProvider>
  )
}
