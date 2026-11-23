/* The Download page: what is downloading, what finished and what is blocked. Its settings view holds the indexers
   and the download clients (with remote path mappings); the built-in engines' settings join it later. */
import { useParams, useSearchParams } from 'react-router'
import { Tabs, tabPanelId } from '@kow/shared'
import { DOWNLOAD_PATH, DOWNLOAD_SETTINGS } from '../components/navItems'
import { SettingsToggle } from '../components/SettingsToggle'
import { useNavigate } from '../router'
import { BlocklistPanel, ClientsPanel, HistoryPanel, IndexersPanel, QueuePanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'

const VIEWS = [
  { id: 'queue', label: 'Queue' },
  { id: 'history', label: 'History' },
  { id: 'blocklist', label: 'Blocklist' },
]

const VIEW_LEADS: Record<string, string> = {
  queue: 'What the download clients are fetching now. kownip adds a download to the library when it is done.',
  history: 'Downloads that were imported, failed or removed.',
  blocklist: 'Releases that failed. kownip does not grab them again.',
}

/** The queue, the history and the blocklist. */
export function Download() {
  const [params, setParams] = useSearchParams()
  const view = VIEWS.some((v) => v.id === params.get('tab')) ? params.get('tab')! : 'queue'
  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row">
        <h1>Download</h1>
        <SettingsToggle open={false} page={DOWNLOAD_PATH} settings={DOWNLOAD_SETTINGS} title="Download settings" />
      </div>
      <p className="acq-lead">{VIEW_LEADS[view]}</p>
      <div className="acq-tabbar">
        <Tabs label="Download" tabs={VIEWS} value={view} onChange={(id) => setParams({ tab: id }, { replace: true })} />
      </div>
      <div role="tabpanel" id={tabPanelId(view)} aria-labelledby={`tab-${view}`} className="acq-view">
        {view === 'queue' ? <QueuePanel /> : view === 'history' ? <HistoryPanel /> : <BlocklistPanel />}
      </div>
    </div>
  )
}

/** The tabs of the Download settings view, one route each (`/download/settings/<id>`). */
export const DOWNLOAD_AREAS = [
  { id: 'indexers', label: 'Indexers' },
  { id: 'clients', label: 'Download clients' },
]

const AREA_LEADS: Record<string, string> = {
  indexers: 'An indexer lists releases. kownip asks every enabled indexer when it searches.',
  clients: 'A download client gets the release that kownip picks. kownip follows the download and adds the files to the library when it is done.',
}

/** The Download settings view: indexers and download clients. */
export function DownloadSettings() {
  const navigate = useNavigate()
  const routeArea = useParams().area
  const area = DOWNLOAD_AREAS.some((a) => a.id === routeArea) ? routeArea! : 'indexers'
  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row">
        <h1>Download</h1>
        <SettingsToggle open page={DOWNLOAD_PATH} settings={DOWNLOAD_SETTINGS} title="Download settings" />
      </div>
      <p className="acq-lead">{AREA_LEADS[area]}</p>
      <div className="acq-tabbar">
        <Tabs label="Download settings" tabs={DOWNLOAD_AREAS} value={area} onChange={(id) => navigate(`${DOWNLOAD_SETTINGS}/${id}`, { replace: true })} />
      </div>
      <div role="tabpanel" id={tabPanelId(area)} aria-labelledby={`tab-${area}`}>
        {area === 'indexers' ? <IndexersPanel /> : <ClientsPanel />}
      </div>
    </div>
  )
}
