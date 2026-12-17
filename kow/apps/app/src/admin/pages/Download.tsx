/* The Download page: what is downloading now (the queue), and its other pages under one tab strip: History,
   Blocklist, Indexers, Clients (with remote path mappings) and Downloader. */
import { useSearchParams } from 'react-router'
import { SettingsTabs, tabPanelId, usePhoneLayout, PageHeader } from '@kow/shared'
import { DOWNLOAD_PATH, DOWNLOAD_VIEWS, whenBuiltin } from '../components/navItems'
import { useBuiltinClientOn } from '../api/queries/downloader'
import { SectionNav } from '../components/SectionNav'
import { Navigate, useNavigate } from '../router'
import { ClientsPanel, IndexersPanel } from './acquisition/ConnectionPanels'
import { GrabsPanel } from './acquisition/GrabsPanel'
import { BlocklistPanel, HistoryPanel } from './acquisition/HistoryPanels'
import { DownloaderPanel } from './downloader/DownloaderPanel'
import { QueuePanel } from './acquisition/QueuePanel'
import './pages.css'
import './Acquisition.css'
import { pageLead } from '../components/PageLead'

type View = 'queue' | 'history' | 'blocklist' | 'indexers' | 'clients' | 'downloader'

const PANELS = { history: HistoryPanel, blocklist: BlocklistPanel, indexers: IndexersPanel, clients: ClientsPanel, downloader: DownloaderPanel }

/** The Download page (the queue, no tabs, or some downloads a link names) and its other pages, one route each under one tab strip. Its pages are in
    the side rail, and in the selector under the title on a phone. */
export function Download({ view = 'queue' }: { view?: View }) {
  const phone = usePhoneLayout()
  // An old link names the page in the query (`/download?tab=history`).
  const params = useSearchParams()[0]
  const old = params.get('tab')
  // A link to some downloads: one request's (`?request=`), or one grab, among its request's (`?grab=`).
  const request = params.get('request') || undefined
  const grab = params.get('grab') || undefined
  const navigate = useNavigate()
  // The Downloader tab is there while a built-in client is on, and while its own page is open.
  const builtin = useBuiltinClientOn()
  if (view === 'queue' && (old === 'history' || old === 'blocklist')) return <Navigate to={`${DOWNLOAD_PATH}/${old}`} replace />
  const Panel = view === 'queue' ? null : PANELS[view]
  return (
    <div className="list-page page-head acquisition-page">
      <PageHeader title="Download" {...pageLead(`download.${view}`)} />
      <SectionNav page={DOWNLOAD_PATH} />
      {Panel === null ? (
        <section className="acq-view" aria-label={request || grab ? 'Downloads' : 'Queue'}>
          {request || grab ? <GrabsPanel key={`${request ?? ''}:${grab ?? ''}`} request={request} grab={grab} /> : <QueuePanel />}
        </section>
      ) : (
        <>
          {!phone && (
            <SettingsTabs label="Download pages" tabs={whenBuiltin(DOWNLOAD_VIEWS, builtin.on || view === 'downloader')} tab={view} onChange={(id) => navigate(`${DOWNLOAD_PATH}/${id}`, { replace: true })} />
          )}
          <div role="tabpanel" id={tabPanelId(view)} aria-labelledby={`tab-${view}`} className="acq-view">
            <Panel />
          </div>
        </>
      )}
    </div>
  )
}
