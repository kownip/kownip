/* The Requests page (the requests that wait for approval), its All page, and its settings view (approval and each
   library's default quality profile). */
import { useSearchParams } from 'react-router'
import { useRequests } from '../api/acquisition'
import { REQUEST_VIEWS, REQUESTS_PATH, REQUESTS_SETTINGS } from '../components/navItems'
import { PageToggle, SettingsToggle } from '../components/SettingsToggle'
import { Navigate } from '../router'
import { RequestSettingsPanel, RequestsPanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'

type View = 'waiting' | 'all'

/** The title row of the Requests page and its other pages: All and Settings open them and go back. */
function RequestsTitle({ view, settings = false }: { view?: View; settings?: boolean }) {
  return (
    <div className="title-row">
      <h1>Requests</h1>
      <span className="acq-title-tools">
        {REQUEST_VIEWS.map((v) => (
          <PageToggle key={v.id} open={view === v.id} page={REQUESTS_PATH} target={`${REQUESTS_PATH}/${v.id}`} label={v.label} />
        ))}
        <SettingsToggle open={settings} page={REQUESTS_PATH} settings={REQUESTS_SETTINGS} title="Requests settings" />
      </span>
    </div>
  )
}

/** The Requests page: the requests that wait for approval. Its All page (`/requests/all`) lists every request. */
export function Requests({ view = 'waiting' }: { view?: View }) {
  const old = useSearchParams()[0].get('tab')
  const waiting = (useRequests().data?.items ?? []).filter((r) => r.state === 'pending').length
  if (view === 'waiting' && old === 'all') return <Navigate to={`${REQUESTS_PATH}/all`} replace />
  return (
    <div className="list-page page-head acquisition-page">
      <RequestsTitle view={view} />
      <p className="acq-lead">
        {view === 'waiting'
          ? `${waiting === 1 ? '1 request waits' : `${waiting} requests wait`} for approval. kownip searches for a request when it is approved, and again later while nothing is found.`
          : 'Every request and what happened to it.'}
      </p>
      <section aria-label={view === 'waiting' ? 'Waiting' : 'All requests'}>
        <RequestsPanel view={view} />
      </section>
    </div>
  )
}

/** The Requests settings view: one panel, no tabs. */
export function RequestSettings() {
  return (
    <div className="list-page page-head acquisition-page">
      <RequestsTitle settings />
      <p className="acq-lead">Whether a request waits for an administrator, and the quality profile each library's requests use.</p>
      <RequestSettingsPanel />
    </div>
  )
}
