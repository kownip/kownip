import { Navigate as AppNavigate, Route, Routes, useLocation, useParams, useSearchParams } from 'react-router'
import { RequireAuth, useAcquisition, useServerInfo } from '@kow/shared'
import { useAdminRoot } from './adminRoot'
import { RecentSignInProvider } from './api/recentSignIn'
import { SystemShell } from './components/SystemShell'
import { Dashboard } from './pages/Dashboard'
import { History } from './pages/insights/History'
import { Insights } from './pages/insights/Insights'
import { Jobs } from './pages/Jobs'
import { JobPage } from './pages/JobPage'
import { Queue } from './pages/Queue'
import { TaskPage } from './pages/TaskPage'
import { Libraries } from './pages/Libraries'
import { More } from './pages/More'
import { JobsSettings, PlaybackSettings, Settings } from './pages/Settings'
import { SegmentsSeries } from './pages/SegmentsSeries'
import { SegmentsFile, SegmentsItem } from './pages/SegmentsFile'
import { Setup } from './pages/Setup'
import { Users } from './pages/Users'
import { UserPage } from './pages/user/UserPage'
import { Apps } from './pages/Apps'
import { AccessKeys } from './pages/AccessKeys'
import { Issues } from './pages/Issues'
import { Logs } from './pages/Logs'
import { Download } from './pages/Download'
import { DownloaderPage } from './pages/downloader/DownloaderPage'
import { ReleaseRules } from './pages/ReleaseSettings'
import { Releases } from './pages/Releases'
import { RequestSettings, Requests } from './pages/Requests'
import { Placeholder } from './pages/Placeholder'
import { PLAYBACK_PATH, PLAYBACK_SETTINGS, SEGMENTS_PATH } from './components/navItems'
import { Navigate, libraryPath } from './router'

function ToLibrary() {
  return <AppNavigate to={libraryPath(useParams().id ?? '')} replace />
}

/** An old History link keeps its filters on the Playback page. */
function ToPlayback() {
  return <Navigate to={`${PLAYBACK_PATH}${useLocation().search}`} replace />
}

/** The Playback page is the play history. An old link to a settings tab (`/playback?area=transcoding`) opens the
    settings view. */
function PlaybackPage() {
  const { search } = useLocation()
  const params = new URLSearchParams(search)
  const area = params.get('area')
  if (area) {
    params.delete('area')
    return <Navigate to={`${PLAYBACK_SETTINGS}/${area}${params.size ? `?${params}` : ''}`} replace />
  }
  return <History />
}

/** Where each tab of the old Acquisition page lives now. */
const ACQUISITION_MOVES: Record<string, string> = {
  profiles: '/releases/profiles',
  formats: '/releases/formats',
  sizes: '/releases/sizes',
  naming: '/library/settings/naming',
  indexers: '/download/indexers',
  clients: '/download/clients',
  search: '/releases',
  activity: '/download/history',
  requests: '/requests',
}

/** The old Acquisition page (`/acquisition?area=…`): a link to it opens the page that has the tab now. */
function FromAcquisition() {
  const area = useSearchParams()[0].get('area') ?? 'profiles'
  return <Navigate to={ACQUISITION_MOVES[area] ?? '/releases/profiles'} replace />
}

/** The old settings views of Releases and Download (`/releases/settings/<tab>`): their tabs are pages of their own now. */
function FromOldSettings({ page, first }: { page: string; first: string }) {
  return <Navigate to={`${page}/${useParams().area ?? first}`} replace />
}

/** The old Segments page and the pages under it (`/segments/files/<id>`): all are under the Library settings now. */
function FromSegments() {
  const rest = useParams()['*'] ?? ''
  const { search } = useLocation()
  return <Navigate to={`${SEGMENTS_PATH}${rest && rest !== 'settings' ? `/${rest}` : ''}${search}`} replace />
}

/** The old Developer page (`/developer?area=…`): its API and Diagnostics tabs are tabs of Settings now. */
function FromDeveloper() {
  const area = useSearchParams()[0].get('area') === 'diagnostics' ? 'diagnostics' : 'api'
  return <Navigate to={`/settings?area=${area}`} replace />
}

/** The pages that find and download new media. */
const ACQUISITION_ROUTES = (
  <>
    <Route path="requests" element={<Requests />} />
    <Route path="requests/settings" element={<RequestSettings />} />
    <Route path="releases" element={<Releases />} />
    <Route path="releases/profiles" element={<ReleaseRules area="profiles" />} />
    <Route path="releases/formats" element={<ReleaseRules area="formats" />} />
    <Route path="releases/sizes" element={<ReleaseRules area="sizes" />} />
    <Route path="releases/settings" element={<Navigate to="/releases/profiles" replace />} />
    <Route path="releases/settings/:area" element={<FromOldSettings page="/releases" first="profiles" />} />
    <Route path="download" element={<Download />} />
    <Route path="download/history" element={<Download view="history" />} />
    <Route path="download/blocklist" element={<Download view="blocklist" />} />
    <Route path="download/indexers" element={<Download view="indexers" />} />
    <Route path="download/clients" element={<Download view="clients" />} />
    <Route path="download/clients/:id" element={<DownloaderPage />} />
    {/* The old page of every built-in client: each downloader has its own page under Clients now. */}
    <Route path="download/downloader" element={<Navigate to="/download/clients" replace />} />
    <Route path="download/settings" element={<Navigate to="/download/indexers" replace />} />
    <Route path="download/settings/:area" element={<FromOldSettings page="/download" first="indexers" />} />
    <Route path="acquisition" element={<FromAcquisition />} />
  </>
)

/** A server's answer decides whether the pages above exist, so until it arrives their address is not yet wrong. */
function NotFound() {
  return useServerInfo().isPending ? null : <Placeholder title="Not found" />
}

/** The pages behind the shell, once the gate has let an admin in. A change that needs a recent sign-in asks
    "Confirm it's you" from here. */
export function AdminPages() {
  const acquisition = useAcquisition()
  return (
    <RecentSignInProvider>
      <Routes>
        <Route element={<SystemShell />}>
          <Route index element={<Navigate to="/dashboard" replace />} />
          <Route path="dashboard" element={<Dashboard />} />
          <Route path="insights" element={<Insights />} />
          {/* The play history is the Playback page now; its settings are behind the Settings button. */}
          <Route path="history" element={<ToPlayback />} />
          <Route path="library" element={<Libraries />} />
          <Route path="library/settings" element={<Navigate to="/library/settings/defaults" replace />} />
          <Route path="library/settings/:area" element={<Settings scope="library" />} />
          <Route path="library/settings/segments/series/:id" element={<SegmentsSeries />} />
          <Route path="library/settings/segments/items/:id" element={<SegmentsItem />} />
          <Route path="library/settings/segments/files/:id" element={<SegmentsFile />} />
          <Route path="libraries" element={<Navigate to="/library" replace />} />
          {/* A library's page is the app's; an old portal link goes there. */}
          <Route path="libraries/:id" element={<ToLibrary />} />
          <Route path="jobs" element={<Jobs />} />
          <Route path="jobs/settings" element={<JobsSettings />} />
          <Route path="jobs/:id" element={<JobPage />} />
          <Route path="queue" element={<Queue />} />
          <Route path="tasks/:id" element={<TaskPage />} />
          <Route path="settings" element={<Settings />} />
          <Route path="playback" element={<PlaybackPage />} />
          <Route path="playback/settings" element={<Navigate to={`${PLAYBACK_SETTINGS}/playback`} replace />} />
          <Route path="playback/settings/:area" element={<PlaybackSettings />} />
          <Route path="segments/*" element={<FromSegments />} />
          <Route path="users" element={<Users />} />
          <Route path="users/:id" element={<UserPage />} />
          <Route path="apps" element={<Apps />} />
          <Route path="apps/keys" element={<AccessKeys />} />
          {/* These pages are the Sharing tab of the Library settings view now. */}
          <Route path="apps/strm" element={<Navigate to="/library/settings/sharing" replace />} />
          <Route path="apps/webdav" element={<Navigate to="/library/settings/sharing" replace />} />
          <Route path="apps/mount" element={<Navigate to="/library/settings/sharing" replace />} />
          {acquisition && ACQUISITION_ROUTES}
          <Route path="issues" element={<Issues />} />
          <Route path="logs" element={<Logs />} />
          {/* The Developer page's tabs are tabs of Settings now. */}
          <Route path="developer" element={<FromDeveloper />} />
          <Route path="more" element={<More />} />
          <Route path="*" element={<NotFound />} />
        </Route>
      </Routes>
    </RecentSignInProvider>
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
