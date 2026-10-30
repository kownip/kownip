import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { useState } from 'react'
import { HashRouter, Route, Routes } from 'react-router'
import { AuthProvider, Login, RequireAuth } from '@kow/shared'
import { Home } from './pages/Home'

/** The sign-in page sits outside the gate; everything else needs a signed-in user, admin or not. */
export function AppRoutes() {
  return (
    <Routes>
      <Route path="login" element={<Login home="/" />} />
      <Route path="*" element={<RequireAuth><Home /></RequireAuth>} />
    </Routes>
  )
}

export function App() {
  const [client] = useState(() => new QueryClient())
  return (
    <QueryClientProvider client={client}>
      <AuthProvider>
        <HashRouter>
          <AppRoutes />
        </HashRouter>
      </AuthProvider>
    </QueryClientProvider>
  )
}
