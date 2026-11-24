/* The Download page: what is downloading, what finished and what is blocked. Its settings view holds the indexers
   and the download clients (with remote path mappings); the built-in engines' settings join it later. */
import { useParams, useSearchParams } from 'react-router'
import { Tabs, tabPanelId, usePhoneLayout } from '@kow/shared'
import { DOWNLOAD_PATH, DOWNLOAD_SETTINGS, DOWNLOAD_TABS as DOWNLOAD_AREAS, DOWNLOAD_VIEWS } from '../components/navItems'
import { SectionGear, SectionNav } from '../components/SectionNav'
import { PageToggle, SettingsToggle } from '../components/SettingsToggle'
import { Navigate, useNavigate } from '../router'
import { BlocklistPanel, ClientsPanel, HistoryPanel, IndexersPanel, QueuePanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'
import { PageLead } from '../components/PageLead'

type View = 'queue' | 'history' | 'blocklist'

/** The title row of the Download page and its other pages. History opens History and Blocklist (one tab strip);
    Settings opens the settings view. Pressed again, each goes back to the queue. */
function DownloadTitle({ view, settings = false }: { view?: View; settings?: boolean }) {
  return (
    <div className="title-row">
      <h1>Download</h1>
      <span className="acq-title-tools">
        <PageToggle open={view === 'history' || view === 'blocklist'} page={DOWNLOAD_PATH} target={`${DOWNLOAD_PATH}/history`} label="History" />
        <SettingsToggle open={settings} page={DOWNLOAD_PATH} settings={DOWNLOAD_SETTINGS} title="Download settings" />
        <SectionGear page={DOWNLOAD_PATH} />
      </span>
    </div>
  )
}

/** The Download page (the queue) and its other pages, History and Blocklist, one route each. */
export function Download({ view = 'queue' }: { view?: View }) {
  const phone = usePhoneLayout()
  // An old link names the page in the query (`/download?tab=history`).
  const old = useSearchParams()[0].get('tab')
  const navigate = useNavigate()
  if (view === 'queue' && (old === 'history' || old === 'blocklist')) return <Navigate to={`${DOWNLOAD_PATH}/${old}`} replace />
  return (
    <div className="list-page page-head acquisition-page">
      <DownloadTitle view={view} />
      <PageLead id={`download.${view}`} />
      <SectionNav page={DOWNLOAD_PATH} />
      {view === 'queue' ? (
        <section className="acq-view" aria-label="Queue"><QueuePanel /></section>
      ) : (
        <>
          <div className="acq-tabbar">
            {!phone && <Tabs label="History" tabs={DOWNLOAD_VIEWS} value={view} onChange={(id) => navigate(`${DOWNLOAD_PATH}/${id}`, { replace: true })} />}
          </div>
          <div role="tabpanel" id={tabPanelId(view)} aria-labelledby={`tab-${view}`} className="acq-view">
            {view === 'history' ? <HistoryPanel /> : <BlocklistPanel />}
          </div>
        </>
      )}
    </div>
  )
}

/** The Download settings view: indexers and download clients. */
export function DownloadSettings() {
  const navigate = useNavigate()
  const routeArea = useParams().area
  const area = DOWNLOAD_AREAS.some((a) => a.id === routeArea) ? routeArea! : 'indexers'
  return (
    <div className="list-page page-head acquisition-page">
      <DownloadTitle settings />
      <PageLead id={area === 'clients' ? 'download.clients' : 'download.indexers'} />
      <div className="acq-tabbar">
        <Tabs phoneMenu label="Download settings" tabs={DOWNLOAD_AREAS} value={area} onChange={(id) => navigate(`${DOWNLOAD_SETTINGS}/${id}`, { replace: true })} />
      </div>
      <div role="tabpanel" id={tabPanelId(area)} aria-labelledby={`tab-${area}`}>
        {area === 'indexers' ? <IndexersPanel /> : <ClientsPanel />}
      </div>
    </div>
  )
}
