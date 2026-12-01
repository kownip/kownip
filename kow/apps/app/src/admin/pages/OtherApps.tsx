/* The Apps section's pages for apps that read the library: Access keys, .strm export, WebDAV and the local mount, one
   route each under one tab strip. The section's first page (/apps) is the sign-in apps page (Apps.tsx).
   Each panel renders its own tab panel element from `panel`, so a page toolbar (Access keys) can sit outside it, as a
   direct child of the page: the phone header (page-head) puts the toolbar's tools on the title's row. */
import { Tabs, tabPanelId, usePhoneLayout } from '@kow/shared'
import type { TabPanelProps } from './otherAppsModel'
import { APPS_PATH, APPS_VIEWS } from '../components/navItems'
import { PageLead } from '../components/PageLead'
import { SectionNav } from '../components/SectionNav'
import { useNavigate } from '../router'
import { AccessKeysPanel } from './AccessKeys'
import { LocalMountPanel } from './LocalMount'
import { StrmExportPanel } from './StrmExport'
import { WebDavPanel } from './WebDav'
import './pages.css'
import './Acquisition.css'
import './Settings.css'
import './Apps.css'
import './OtherApps.css'

type View = 'keys' | 'strm' | 'webdav' | 'mount'

const PANELS = { keys: AccessKeysPanel, strm: StrmExportPanel, webdav: WebDavPanel, mount: LocalMountPanel }

export function OtherApps({ view }: { view: View }) {
  const phone = usePhoneLayout()
  const navigate = useNavigate()
  const Panel = PANELS[view]
  return (
    <div className="list-page page-head acquisition-page settings-page other-apps-page">
      <div className="title-row"><h1>Apps</h1></div>
      <PageLead id={`apps.${view}`} />
      <SectionNav page={APPS_PATH} />
      {!phone && (
        <div className="acq-tabbar">
          <Tabs label="Apps pages" tabs={APPS_VIEWS} value={view} onChange={(id) => navigate(`${APPS_PATH}/${id}`, { replace: true })} />
        </div>
      )}
      <Panel panel={{ role: 'tabpanel', id: tabPanelId(view), 'aria-labelledby': `tab-${view}`, className: 'acq-view' } satisfies TabPanelProps} />
    </div>
  )
}
