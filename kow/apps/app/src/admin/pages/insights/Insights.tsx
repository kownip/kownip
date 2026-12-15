import { useState } from 'react'
import { PageHeader, RefreshIcon, ResetIcon, Select, usePhoneLayout } from '@kow/shared'
import { useRefreshInsights, type InsightsSort } from '../../api/queries/insights'
import { LineTabs, lineTabIds } from '../../components/LineTabs'
import { pageLead } from '../../components/PageLead'
import { Link } from '../../router'
import { BandwidthTab } from './BandwidthTab'
import { DevicesTab } from './DevicesTab'
import { DetailHost } from './InsightsDetail'
import { RangeDetails, RangeMenu, ScopeFilters, choice } from './InsightsFilterBar'
import { LibraryTab } from './LibraryTab'
import { LiveTab } from './LiveTab'
import { PeopleTab } from './PeopleTab'
import { DEFAULT_PEOPLE_SORT, isPeopleSort, parsePage, PEOPLE_SEARCH_MAX } from './peopleModel'
import { PlaybackTab } from './PlaybackTab'
import { ProblemsTab } from './ProblemsTab'
import { TitlesTab } from './TitlesTab'
import { TABS, isSort, isTab, type TabId } from './insightsModel'
import type { TabProps } from './InsightsParts'
import { useInsightsView } from './useInsightsView'
import '../pages.css'
import './Insights.css'

/** The parameters of one tab's list, cleared when the tab changes. */
const TAB_KEYS = ['sort', 'q', 'page'] as const

/** The tabs that list sessions by a label (a client, a resolution, a person): they take the minimum-sessions filter,
    kept in the address as `?min=5`. */
const SESSION_TABS: readonly TabId[] = ['devices', 'bandwidth', 'problems']
const MIN_CHOICES = [2, 5, 10, 25] as const
const parseMin = (v: string | null) => {
  const n = Number(v)
  return Number.isInteger(n) && n > 0 && n <= 1_000_000 ? n : 0
}

/** The admin Insights page: what people watched and how the server delivered it, over a range. It is laid out as a page
    of data, not as settings. The range sets the scope of the whole page, so its menu is in the header (RangeMenu); the
    filters that slice the data (Library, User, Minimum sessions) end the tab line; then the open tab's figures and
    cards. On a phone the filters are one Filters button in the header that opens a sheet. The view lives in the address (`?tab=titles&range=custom&from=2026-11-01&to=2026-11-30&tz=UTC&library=…
    &user=…&sort=watch`), so a reload or a shared link opens the same view. A parameter at its default is left out; the
    time zone is left out while it is the browser's. `?title=movie:<id>` and `?person=<id>` open the detail sheet of a
    title or a person over the page. */
export function Insights() {
  const view = useInsightsView(['min'])
  const { params, set, update, range, filtered, reset } = view
  const tabParam = params.get('tab')
  // Live is the first tab and the default: `?tab=` with no value, or none, opens it.
  const tab: TabId = isTab(tabParam) ? tabParam : 'live'
  // Live data has no range, so the filters (and Reset, which clears them) are left out on that tab.
  const live = tab === 'live'
  const phone = usePhoneLayout()
  const sessionTab = SESSION_TABS.includes(tab)
  const min = sessionTab ? parseMin(params.get('min')) : 0
  const filters = min > 0 ? { ...view.filters, min_sessions: min } : view.filters
  const sortParam = params.get('sort')
  const sort: InsightsSort = isSort(sortParam) ? sortParam : 'plays'
  // The People tab has its own orders under the same `sort`, and its own search (`q`) and page (`page`).
  const peopleSort = isPeopleSort(sortParam) ? sortParam : DEFAULT_PEOPLE_SORT
  const peopleQ = (params.get('q') ?? '').slice(0, PEOPLE_SEARCH_MAX)
  const peoplePage = parsePage(params.get('page'))
  const { refresh, fetching } = useRefreshInsights()
  // "Refreshing…" answers the button; a tab that loads by itself (a new range) only dims its figures.
  const [refreshing, setRefreshing] = useState(false)
  const props: TabProps = { filters, all: range === 'all' }
  const ids = lineTabIds('ins', tab)

  const minSelect = sessionTab && (
    <Select
      name="Minimum sessions"
      value={min > 0 ? `At least ${min.toLocaleString()}` : 'Any'}
      items={[
        choice('Any number of sessions', min === 0, () => set('min', null)),
        ...(min > 0 && !MIN_CHOICES.some((n) => n === min) ? [choice(`At least ${min.toLocaleString()} sessions`, true, () => undefined)] : []),
        ...MIN_CHOICES.map((n) => choice(`At least ${n} sessions`, n === min, () => set('min', String(n)))),
      ]}
    />
  )

  const body = () => {
    switch (tab) {
      case 'live': return <LiveTab />
      case 'playback': return <PlaybackTab {...props} />
      case 'titles': return <TitlesTab {...props} sort={sort} onSort={(s) => set('sort', s === 'plays' ? null : s)} />
      case 'library': return <LibraryTab {...props} />
      case 'people': return (
        <PeopleTab
          {...props}
          view={{
            q: peopleQ,
            sort: peopleSort,
            page: peoplePage,
            // A new search or order starts again at the first page.
            onQ: (q) => update((p) => { if (q) p.set('q', q); else p.delete('q'); p.delete('page') }),
            onSort: (next) => update((p) => { if (next === DEFAULT_PEOPLE_SORT) p.delete('sort'); else p.set('sort', next); p.delete('page') }),
            onPage: (n) => set('page', n <= 1 ? null : String(n)),
          }}
        />
      )
      case 'devices': return <DevicesTab {...props} />
      case 'bandwidth': return <BandwidthTab {...props} />
      case 'problems': return <ProblemsTab {...props} />
    }
  }

  return (
    <DetailHost filters={view.filters} all={range === 'all'}>
      <div className="page-head ins-page">
        <PageHeader
          title="Insights"
          {...pageLead('insights')}
          actions={
            <div className="kow-page-actions ins-actions">
              {(filtered || min > 0) && !live && (
                <button type="button" className="btn ghost" onClick={reset}>
                  <ResetIcon />Reset
                </button>
              )}
              <Link className="btn" to="/playback">Play history</Link>
              {!live && <RangeMenu view={view} />}
              {!live && phone && <ScopeFilters view={view} sheet active={min > 0 ? 1 : 0}>{minSelect}</ScopeFilters>}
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
          {!live && <RangeDetails view={view} />}
          <div className="ins-tabline">
            <LineTabs label="Insights" prefix="ins" tabs={TABS.map((t) => ({ id: t.id, label: t.label }))} value={tab} onChange={(id) => update((p) => {
              if (id === 'live') p.delete('tab')
              else p.set('tab', id)
              // The sort, the name search and the page belong to one tab: a new tab starts with its own.
              for (const key of TAB_KEYS) p.delete(key)
            })} />
            {!live && !phone && <ScopeFilters view={view}>{minSelect}</ScopeFilters>}
          </div>
          <div className="ins-panel" role="tabpanel" id={ids.panel} aria-labelledby={ids.tab}>
            {body()}
          </div>
        </div>
      </div>
    </DetailHost>
  )
}
