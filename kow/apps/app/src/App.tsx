import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { lazy, Suspense, useState } from 'react'
import { HashRouter, Route, Routes } from 'react-router'
import { AuthPending, AuthProvider, Login, RequireAuth, ToastProvider } from '@kow/shared'
import { HomePage } from './home/HomePage'
import { PreferencesPage } from './preferences/PreferencesPage'
import { DiscoverPage, OnlineSearchPage } from './search/SearchPages'
import { LibraryPage, TitlePage } from './title/TitlePages'
import { PlayerProvider } from './player/PlayerHost'
import { tokensChrome } from './home/TokensChrome'
import { AdminRoutes, loadAdmin } from './adminChunk'

/** The admin portal is its own chunk: a viewer who never opens /admin never downloads it. Once it is loaded (a
    page transition into it loads it first) it renders at once; otherwise it suspends until it arrives. */
const AdminLazy = lazy(() => loadAdmin().then((component) => ({ default: component })))
function AdminEntry() {
  return AdminRoutes ? <AdminRoutes /> : <Suspense fallback={<AuthPending />}><AdminLazy /></Suspense>
}

/** The sign-in page sits outside the gate; everything else needs a signed-in user, admin or not. The admin
    portal does its own gate (it also hosts first-run setup, which cannot be behind a sign-in). */
export function AppRoutes() {
  return (
    <Routes>
      <Route path="login" element={<Login home="/" setupPath="/admin/setup" />} />
      <Route path="admin/*" element={<AdminEntry />} />
      <Route path="preferences/:section?" element={<RequireAuth><ToastProvider><PreferencesPage /></ToastProvider></RequireAuth>} />
      <Route path="search/online" element={<RequireAuth><ToastProvider><OnlineSearchPage /></ToastProvider></RequireAuth>} />
      <Route path="discover/:id" element={<RequireAuth><ToastProvider><DiscoverPage /></ToastProvider></RequireAuth>} />
      <Route path="title/:id" element={<RequireAuth><ToastProvider><TitlePage /></ToastProvider></RequireAuth>} />
      <Route path="watch/:id" element={<RequireAuth><div /></RequireAuth>} />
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
          </PlayerProvider>
        </HashRouter>
      </AuthProvider>
    </QueryClientProvider>
  )
}
