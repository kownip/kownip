import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { useState } from 'react'
import { HashRouter, Navigate, Route, Routes } from 'react-router'
import { AuthProvider } from './api/auth'
import { AppShell } from './components/AppShell'
import { RequireAuth } from './components/RequireAuth'
import { Dashboard } from './pages/Dashboard'
import { Jobs } from './pages/Jobs'
import { JobPage } from './pages/JobPage'
import { Libraries } from './pages/Libraries'
import { Login } from './pages/Login'
import { LibraryItems } from './pages/LibraryItems'
import { More } from './pages/More'
import { Settings } from './pages/Settings'
import { Setup } from './pages/Setup'
import { Users } from './pages/Users'
import { ApiDocs } from './pages/ApiDocs'
import { Placeholder } from './pages/Placeholder'

const PLACEHOLDERS: [path: string, title: string][] = [
  ['inspector', 'Inspector'],
  ['policy', 'Policy'],
  ['acquisition', 'Acquisition'],
  ['logs', 'Logs'],
]

export function AppRoutes() {
  return (
    <Routes>
      <Route element={<AppShell />}>
        <Route index element={<Navigate to="/dashboard" replace />} />
        <Route path="dashboard" element={<Dashboard />} />
        <Route path="libraries" element={<Libraries />} />
        <Route path="libraries/:id" element={<LibraryItems />} />
        <Route path="jobs" element={<Jobs />} />
        <Route path="jobs/:id" element={<JobPage />} />
        <Route path="settings" element={<Settings />} />
        <Route path="users" element={<Users />} />
        <Route path="api-docs" element={<ApiDocs />} />
        <Route path="more" element={<More />} />
        {PLACEHOLDERS.map(([path, title]) => (
          <Route key={path} path={path} element={<Placeholder title={title} />} />
        ))}
        <Route path="*" element={<Placeholder title="Not found" />} />
      </Route>
    </Routes>
  )
}

/** The login page sits outside the shell; everything else is behind the gate. */
export function AuthRoutes() {
  return (
    <Routes>
      <Route path="login" element={<Login />} />
      <Route path="setup" element={<Setup />} />
      <Route path="*" element={<RequireAuth><AppRoutes /></RequireAuth>} />
    </Routes>
  )
}

export function App() {
  const [client] = useState(() => new QueryClient())
  return (
    <QueryClientProvider client={client}>
      <AuthProvider>
        <HashRouter>
          <AuthRoutes />
        </HashRouter>
      </AuthProvider>
    </QueryClientProvider>
  )
}
