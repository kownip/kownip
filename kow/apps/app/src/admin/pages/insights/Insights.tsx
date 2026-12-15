import { useState } from 'react'
import { PageHeader, RefreshIcon, ResetIcon } from '@kow/shared'
import { useRefreshInsights, type InsightsSort } from '../../api/queries/insights'
import { LineTabs, lineTabIds } from '../../components/LineTabs'
import { pageLead } from '../../components/PageLead'
import { Link } from '../../router'
import { BandwidthTab } from './BandwidthTab'
import { DevicesTab } from './DevicesTab'
import { DetailHost } from './InsightsDetail'
import { InsightsFilterBar } from './InsightsFilterBar'
import { LibraryTab } from './LibraryTab'
import { LiveTab } from './LiveTab'
import { PeopleTab } from './PeopleTab'
import { PlaybackTab } from './PlaybackTab'
import { ProblemsTab } from './ProblemsTab'
import { TitlesTab } from './TitlesTab'
import { TABS, isSort, isTab, type TabId } from './insightsModel'
import type { TabProps } from './InsightsParts'
import { useInsightsView } from './useInsightsView'
import '../pages.css'
import './Insights.css'

/** The admin Insights page: what people watched and how the server delivered it, over a range. It is laid out as a page
    of data, not as settings: the header, a row of line tabs, the filters under them, then the open tab's figures and
    cards. The view lives in the address (`?tab=titles&range=custom&from=2026-11-01&to=2026-11-30&tz=UTC&library=…
    &user=…&sort=watch`), so a reload or a shared link opens the same view. A parameter at its default is left out; the
    time zone is left out while it is the browser's. `?title=movie:<id>` and `?person=<id>` open the detail sheet of a
    title or a person over the page. */
export function Insights() {
  const view = useInsightsView()
  const { params, set, range, filters, filtered, reset } = view
  const tabParam = params.get('tab')
  // Live is the first tab and the default: `?tab=` with no value, or none, opens it.
  const tab: TabId = isTab(tabParam) ? tabParam : 'live'
  // Live data has no range, so the filters (and Reset, which clears them) are left out on that tab.
  const live = tab === 'live'
  const sortParam = params.get('sort')
  const sort: InsightsSort = isSort(sortParam) ? sortParam : 'plays'
  const { refresh, fetching } = useRefreshInsights()
  // "Refreshing…" answers the button; a tab that loads by itself (a new range) only dims its figures.
  const [refreshing, setRefreshing] = useState(false)
  const props: TabProps = { filters, all: range === 'all' }
  const ids = lineTabIds('ins', tab)

  const body = () => {
    switch (tab) {
      case 'live': return <LiveTab />
      case 'playback': return <PlaybackTab {...props} />
      case 'titles': return <TitlesTab {...props} sort={sort} onSort={(s) => set('sort', s === 'plays' ? null : s)} />
      case 'library': return <LibraryTab {...props} />
      case 'people': return <PeopleTab {...props} />
      case 'devices': return <DevicesTab {...props} />
      case 'bandwidth': return <BandwidthTab {...props} />
      case 'problems': return <ProblemsTab {...props} />
    }
  }

  return (
    <DetailHost filters={filters} all={range === 'all'}>
      <div className="page-head ins-page">
        <PageHeader
          title="Insights"
          {...pageLead('insights')}
          actions={
            <div className="kow-page-actions ins-actions">
              {filtered && !live && (
                <button type="button" className="btn ghost" onClick={reset}>
                  <ResetIcon />Reset
                </button>
              )}
              <Link className="btn" to="/history">Play history</Link>
              <button
                type="button"
                className="btn ins-refresh"
                disabled={refreshing || fetching}
                aria-busy={refreshing || undefined}
                onClick={() => {
                  setRefreshing(true)
                  void refresh().finally(() => setRefreshing(false))
                }}
              >
                <RefreshIcon />{refreshing ? 'Refreshing…' : 'Refresh'}
              </button>
            </div>
          }
        />
        <div className="ins-view">
          <LineTabs label="Insights" prefix="ins" tabs={TABS.map((t) => ({ id: t.id, label: t.label }))} value={tab} onChange={(id) => set('tab', id === 'live' ? null : id)} />
          {!live && <InsightsFilterBar view={view} />}
          <div className="ins-panel" role="tabpanel" id={ids.panel} aria-labelledby={ids.tab}>
            {body()}
          </div>
        </div>
      </div>
    </DetailHost>
  )
}
