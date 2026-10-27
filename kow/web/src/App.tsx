import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { useState } from 'react'
import { HashRouter, Navigate, Route, Routes, useLocation } from 'react-router'
import { AppShell } from './components/AppShell'
import { Dashboard } from './pages/Dashboard'
import { Libraries } from './pages/Libraries'
import { LibrariesMock } from './pages/LibrariesMock'
import { Placeholder } from './pages/Placeholder'

const PLACEHOLDERS: [path: string, title: string][] = [
  ['inspector', 'Inspector'],
  ['policy', 'Policy'],
  ['acquisition', 'Acquisition'],
  ['users', 'Users'],
  ['logs', 'Logs'],
  ['api-docs', 'API docs'],
]

/** The redesign mock is a separate screen behind ?mock, so the live route is untouched. */
function LibrariesRoute() {
  const { search } = useLocation()
  return new URLSearchParams(search).has('mock') ? <LibrariesMock /> : <Libraries />
}

export function AppRoutes() {
  return (
    <Routes>
      <Route element={<AppShell />}>
        <Route index element={<Navigate to="/libraries" replace />} />
        <Route path="dashboard" element={<Dashboard />} />
        <Route path="libraries" element={<LibrariesRoute />} />
        {PLACEHOLDERS.map(([path, title]) => (
          <Route key={path} path={path} element={<Placeholder title={title} />} />
        ))}
        <Route path="*" element={<Placeholder title="Not found" />} />
      </Route>
    </Routes>
  )
}

export function App() {
  const [client] = useState(() => new QueryClient())
  return (
    <QueryClientProvider client={client}>
      <HashRouter>
        <AppRoutes />
      </HashRouter>
    </QueryClientProvider>
  )
}
