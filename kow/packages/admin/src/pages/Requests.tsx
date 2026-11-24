/* The Requests page (the requests that wait for approval), its All page, and its settings view (approval and each
   library's default quality profile). */
import { useSearchParams } from 'react-router'
import { useRequests } from '../api/acquisition'
import { REQUEST_VIEWS, REQUESTS_PATH, REQUESTS_SETTINGS } from '../components/navItems'
import { SectionGear, SectionNav } from '../components/SectionNav'
import { PageToggle, SettingsToggle } from '../components/SettingsToggle'
import { Navigate } from '../router'
import { RequestSettingsPanel, RequestsPanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'
import { PageLead } from '../components/PageLead'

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
        <SectionGear page={REQUESTS_PATH} />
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
      <PageLead id={view === 'waiting' ? 'requests.waiting' : 'requests.all'}
        description={view === 'waiting' ? `${waiting === 1 ? '1 request waits' : `${waiting} requests wait`} for approval. kownip searches for a request when it is approved, and again later while nothing is found.` : undefined} />
      <SectionNav page={REQUESTS_PATH} />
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
      <PageLead id="requests.settings" />
      <RequestSettingsPanel />
    </div>
  )
}
