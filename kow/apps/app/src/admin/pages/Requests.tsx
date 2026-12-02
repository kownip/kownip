/* The Requests page (the requests that wait for approval), its All page, and its settings view (approval and each
   library's default quality profile). */
import { useSearchParams } from 'react-router'
import { useRequests } from '../api/acquisition'
import { REQUESTS_PATH, REQUESTS_SETTINGS } from '../components/navItems'
import { SectionGear, SectionNav } from '../components/SectionNav'
import { SettingsToggle } from '../components/SettingsToggle'
import { Navigate } from '../router'
import { RequestSettingsPanel, RequestsPanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'
import { PageLead } from '../components/PageLead'

type View = 'waiting' | 'all'

/** The title row of the Requests page: Settings opens the settings view and goes back. All is in the side rail. */
function RequestsTitle({ settings = false }: { settings?: boolean }) {
  return (
    <div className="kow-page-title">
      <h1>Requests</h1>
      <span className="acq-title-tools">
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
      <RequestsTitle />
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
