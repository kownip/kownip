import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { lazy, Suspense, useEffect, useState } from 'react'
import { HashRouter, Route, Routes } from 'react-router'
import { AuthPending, AuthProvider, Login, RequireAuth, ToastProvider } from '@kow/shared'
import { HomePage } from './home/HomePage'
import { PreferencesPage } from './preferences/PreferencesPage'
import { DiscoverPage, SearchPage } from './search/SearchPages'
import { LibrariesPage } from './libraries/LibrariesPage'
import { LibraryPage, TitlePage } from './title/TitlePages'
import { PlayerProvider } from './player/PlayerHost'
import { tokensChrome } from './home/TokensChrome'
import { AdminRoutes, loadAdmin } from './adminChunk'
import { KeyboardHelp } from './help/KeyboardHelp'

/** The admin portal is its own chunk: a viewer who never opens /admin never downloads it. Once it is loaded (a
    page transition into it loads it first) it renders at once; otherwise it suspends until it arrives. */
const AdminLazy = lazy(() => loadAdmin().then((component) => ({ default: component })))
function AdminEntry() {
  return AdminRoutes ? <AdminRoutes /> : <Suspense fallback={<AuthPending />}><AdminLazy /></Suspense>
}

/** The sign-in page sits outside the gate; everything else needs a signed-in user, admin or not. The admin
    portal does its own gate (it also hosts first-run setup, which cannot be behind a sign-in). */
export function AppRoutes() {
  useEffect(() => {
    const start = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || !['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(event.key) || document.activeElement !== document.body) return
      if (document.querySelector('dialog[open], [role="dialog"], [role="menu"], .pl[data-mode="full"]')) return
      const selector = 'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])'
      const candidates = document.querySelectorAll<HTMLElement>(`main ${selector.replaceAll(', ', ', main ')}`)
      const target = [...candidates].find((element) => !element.closest('[hidden], [inert], [aria-hidden="true"]') && getComputedStyle(element).display !== 'none' && getComputedStyle(element).visibility !== 'hidden')
      if (!target) return
      event.preventDefault()
      target.focus({ preventScroll: true })
      target.scrollIntoView?.({ behavior: 'smooth', block: 'nearest', inline: 'nearest' })
    }
    document.addEventListener('keydown', start)
    return () => document.removeEventListener('keydown', start)
  }, [])
  return (
    <Routes>
      <Route path="login" element={<Login home="/" setupPath="/admin/setup" />} />
      <Route path="admin/*" element={<AdminEntry />} />
      <Route path="preferences/:section?" element={<RequireAuth><ToastProvider><PreferencesPage /></ToastProvider></RequireAuth>} />
      <Route path="search" element={<RequireAuth><ToastProvider><SearchPage /></ToastProvider></RequireAuth>} />
      <Route path="discover/:id" element={<RequireAuth><ToastProvider><DiscoverPage /></ToastProvider></RequireAuth>} />
      <Route path="title/:id" element={<RequireAuth><ToastProvider><TitlePage /></ToastProvider></RequireAuth>} />
      <Route path="watch/:id" element={<RequireAuth><div /></RequireAuth>} />
      <Route path="library" element={<RequireAuth><ToastProvider><LibrariesPage /></ToastProvider></RequireAuth>} />
      <Route path="library/:id" element={<RequireAuth><ToastProvider><LibraryPage /></ToastProvider></RequireAuth>} />
      <Route path="*" element={<RequireAuth><ToastProvider><HomePage chrome={tokensChrome} /></ToastProvider></RequireAuth>} />
    </Routes>
  )
}

export function App() {
  const [client] = useState(() => new QueryClient())
  return (
    <QueryClientProvider client={client}>
      <AuthProvider>
        <HashRouter useTransitions={false}>
          <PlayerProvider>
            <AppRoutes />
            <KeyboardHelp />
          </PlayerProvider>
        </HashRouter>
      </AuthProvider>
    </QueryClientProvider>
  )
}
