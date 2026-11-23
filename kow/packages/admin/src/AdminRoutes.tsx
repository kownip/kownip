import { Navigate as AppNavigate, Route, Routes, useParams } from 'react-router'
import { RequireAuth } from '@kow/shared'
import { useAdminRoot } from './adminRoot'
import { SystemShell } from './components/SystemShell'
import { Dashboard } from './pages/Dashboard'
import { Jobs } from './pages/Jobs'
import { JobPage } from './pages/JobPage'
import { Queue } from './pages/Queue'
import { TaskPage } from './pages/TaskPage'
import { Libraries } from './pages/Libraries'
import { More } from './pages/More'
import { PlaybackSettings, Settings } from './pages/Settings'
import { Setup } from './pages/Setup'
import { Users } from './pages/Users'
import { Apps } from './pages/Apps'
import { Developer } from './pages/Developer'
import { Issues } from './pages/Issues'
import { Logs } from './pages/Logs'
import { Acquisition } from './pages/Acquisition'
import { Placeholder } from './pages/Placeholder'
import { Navigate, libraryPath } from './router'

function ToLibrary() {
  return <AppNavigate to={libraryPath(useParams().id ?? '')} replace />
}

/** The pages behind the shell, once the gate has let an admin in. */
export function AdminPages() {
  return (
    <Routes>
      <Route element={<SystemShell />}>
        <Route index element={<Navigate to="/dashboard" replace />} />
        <Route path="dashboard" element={<Dashboard />} />
        <Route path="library" element={<Libraries />} />
        <Route path="library/settings" element={<Navigate to="/library/settings/defaults" replace />} />
        <Route path="library/settings/:area" element={<Settings scope="library" />} />
        <Route path="libraries" element={<Navigate to="/library" replace />} />
        {/* A library's page is the app's; an old portal link goes there. */}
        <Route path="libraries/:id" element={<ToLibrary />} />
        <Route path="jobs" element={<Jobs />} />
        <Route path="jobs/:id" element={<JobPage />} />
        <Route path="queue" element={<Queue />} />
        <Route path="tasks/:id" element={<TaskPage />} />
        <Route path="settings" element={<Settings />} />
        <Route path="playback" element={<PlaybackSettings />} />
        <Route path="users" element={<Users />} />
        <Route path="apps" element={<Apps />} />
        <Route path="acquisition" element={<Acquisition />} />
        <Route path="issues" element={<Issues />} />
        <Route path="logs" element={<Logs />} />
        <Route path="developer" element={<Developer />} />
        <Route path="more" element={<More />} />
        <Route path="*" element={<Placeholder title="Not found" />} />
      </Route>
    </Routes>
  )
}

/** The admin portal, for the app to mount at `admin/*`. Sign-in is the app's own page; first-run setup sits
    outside the gate, and everything else needs an admin. */
export function AdminRoutes() {
  useAdminRoot()
  return (
    <Routes>
      <Route path="setup" element={<Setup />} />
      <Route path="*" element={<RequireAuth admin><AdminPages /></RequireAuth>} />
    </Routes>
  )
}
