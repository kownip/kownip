import { Route, Routes } from 'react-router'
import { Login } from '@kow/shared'
import { AdminPages, AdminRoutes } from './AdminRoutes'

/* Test-only. The portal is mounted by the app at admin/*, so tests start at adminPath('/jobs') and so on. */

/** The pages behind the shell, with no sign-in gate. */
export function PagesMount() {
  return (
    <Routes>
      <Route path="admin/*" element={<AdminPages />} />
    </Routes>
  )
}

/** The app's routes around the portal, as apps/app/src/App.tsx lays them out (the portal cannot import
    the app): the app's sign-in page, and the gated portal. */
export function PortalMount() {
  return (
    <Routes>
      <Route path="login" element={<Login home="/" setupPath="/admin/setup" />} />
      <Route path="admin/*" element={<AdminRoutes />} />
    </Routes>
  )
}
