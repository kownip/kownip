/* The Download page: what is downloading now (the queue), and its other pages under one tab strip: History,
   Blocklist, Indexers and Download Clients (with remote path mappings). */
import { useSearchParams } from 'react-router'
import { Tabs, tabPanelId, usePhoneLayout } from '@kow/shared'
import { DOWNLOAD_PATH, DOWNLOAD_VIEWS } from '../components/navItems'
import { SectionNav } from '../components/SectionNav'
import { Navigate, useNavigate } from '../router'
import { BlocklistPanel, ClientsPanel, GrabsPanel, HistoryPanel, IndexersPanel, QueuePanel } from './AcquisitionDownloads'
import './pages.css'
import './Acquisition.css'
import { PageLead } from '../components/PageLead'

type View = 'queue' | 'history' | 'blocklist' | 'indexers' | 'clients'

const PANELS = { history: HistoryPanel, blocklist: BlocklistPanel, indexers: IndexersPanel, clients: ClientsPanel }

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
  if (view === 'queue' && (old === 'history' || old === 'blocklist')) return <Navigate to={`${DOWNLOAD_PATH}/${old}`} replace />
  const Panel = view === 'queue' ? null : PANELS[view]
  return (
    <div className="list-page page-head acquisition-page">
      <div className="title-row"><h1>Download</h1></div>
      <PageLead id={`download.${view}`} />
      <SectionNav page={DOWNLOAD_PATH} />
      {Panel === null ? (
        <section className="acq-view" aria-label={request || grab ? 'Downloads' : 'Queue'}>
          {request || grab ? <GrabsPanel key={`${request ?? ''}:${grab ?? ''}`} request={request} grab={grab} /> : <QueuePanel />}
        </section>
      ) : (
        <>
          {!phone && (
            <div className="acq-tabbar">
              <Tabs label="Download pages" tabs={DOWNLOAD_VIEWS} value={view} onChange={(id) => navigate(`${DOWNLOAD_PATH}/${id}`, { replace: true })} />
            </div>
          )}
          <div role="tabpanel" id={tabPanelId(view)} aria-labelledby={`tab-${view}`} className="acq-view">
            <Panel />
          </div>
        </>
      )}
    </div>
  )
}
