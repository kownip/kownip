/* The Requests page: the titles people asked for, and its settings view (approval and each library's default
   quality profile). */
import { useSearchParams } from 'react-router'
import { Tabs, tabPanelId } from '@kow/shared'
import { useRequests } from '../api/acquisition'
import { REQUESTS_PATH, REQUESTS_SETTINGS } from '../components/navItems'
import { SettingsToggle } from '../components/SettingsToggle'
import { RequestSettingsPanel, RequestsPanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'

const VIEWS = ['waiting', 'all'] as const
type View = (typeof VIEWS)[number]

/** The requests: Waiting (the ones an administrator must approve or decline) and All. */
export function Requests() {
  const [params, setParams] = useSearchParams()
  const view: View = VIEWS.find((v) => v === params.get('tab')) ?? 'waiting'
  const waiting = (useRequests().data?.items ?? []).filter((r) => r.state === 'pending').length
  const tabs = [
    { id: 'waiting', label: waiting > 0 ? `Waiting (${waiting})` : 'Waiting' },
    { id: 'all', label: 'All' },
  ]
  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row">
        <h1>Requests</h1>
        <SettingsToggle open={false} page={REQUESTS_PATH} settings={REQUESTS_SETTINGS} title="Requests settings" />
      </div>
      <p className="acq-lead">
        Titles that people asked for. kownip searches for a request when it is approved, and again later while nothing is found.
      </p>
      <div className="acq-tabbar">
        <Tabs label="Requests" tabs={tabs} value={view} onChange={(id) => setParams({ tab: id }, { replace: true })} />
      </div>
      <div role="tabpanel" id={tabPanelId(view)} aria-labelledby={`tab-${view}`}>
        <RequestsPanel view={view} />
      </div>
    </div>
  )
}

/** The Requests settings view: one panel, no tabs. */
export function RequestSettings() {
  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row">
        <h1>Requests</h1>
        <SettingsToggle open page={REQUESTS_PATH} settings={REQUESTS_SETTINGS} title="Requests settings" />
      </div>
      <p className="acq-lead">Whether a request waits for an administrator, and the quality profile each library's requests use.</p>
      <RequestSettingsPanel />
    </div>
  )
}
