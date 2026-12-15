import { useMemo, useState } from 'react'
import { useSearchParams } from 'react-router'
import { PageHeader, RefreshIcon, ResetIcon, Select, Surface, TextInput, useNow, type MenuEntry } from '@kow/shared'
import { useRefreshInsights, type InsightsSort } from '../../api/queries/insights'
import { useLibraries } from '../../api/queries/libraries'
import { useUsers } from '../../api/queries/users'
import { LineTabs, lineTabIds } from '../../components/LineTabs'
import { pageLead } from '../../components/PageLead'
import { PresetGroup } from '../../components/PresetGroup'
import { BandwidthTab } from './BandwidthTab'
import { DevicesTab } from './DevicesTab'
import { LibraryTab } from './LibraryTab'
import { LiveTab } from './LiveTab'
import { PeopleTab } from './PeopleTab'
import { DEFAULT_PEOPLE_SORT, isPeopleSort, parsePage, PEOPLE_SEARCH_MAX } from './peopleModel'
import { PlaybackTab } from './PlaybackTab'
import { ProblemsTab } from './ProblemsTab'
import { TitlesTab } from './TitlesTab'
import {
  DEFAULT_RANGE, RANGES, RANGE_LABEL, TABS, browserZone, customDefaults, dayText, filtersOf, isRange, isSort, isTab, isZone, parseDay,
  zoneChoices, zoneName, type RangeId, type TabId,
} from './insightsModel'
import type { TabProps } from './InsightsParts'
import '../pages.css'
import './Insights.css'

/** One choice of a filter menu, ticked when it is the current one. */
const choice = (label: string, checked: boolean, onSelect: () => void): MenuEntry => ({ label, checked, onSelect })

/** The parameters Reset clears: the range, its days, the time zone and the library and user filters. */
/** The parameters of one tab's list, cleared when the tab changes. */
const TAB_KEYS = ['sort', 'q', 'page'] as const

const FILTER_KEYS = ['range', 'from', 'to', 'tz', 'library', 'user'] as const

/** The admin Insights page: what people watched and how the server delivered it, over a range. It is laid out as a page
    of data, not as settings: the header, a row of line tabs, the filters under them, then the open tab's figures and
    cards. The view lives in the address (`?tab=titles&range=custom&from=2026-11-01&to=2026-11-30&tz=UTC&library=…
    &user=…&sort=watch`), so a reload or a shared link opens the same view. A parameter at its default is left out; the
    time zone is left out while it is the browser's. */
export function Insights() {
  const [params, setParams] = useSearchParams()
  const tabParam = params.get('tab')
  // Live is the first tab and the default: `?tab=` with no value, or none, opens it.
  const tab: TabId = isTab(tabParam) ? tabParam : 'live'
  // Live data has no range, so the filters (and Reset, which clears them) are left out on that tab.
  const live = tab === 'live'
  const rangeParam = params.get('range')
  const range: RangeId = isRange(rangeParam) ? rangeParam : DEFAULT_RANGE
  const sortParam = params.get('sort')
  const sort: InsightsSort = isSort(sortParam) ? sortParam : 'plays'
  // The People tab has its own orders under the same `sort`, and its own search (`q`) and page (`page`).
  const peopleSortParam = params.get('sort')
  const peopleSort = isPeopleSort(peopleSortParam) ? peopleSortParam : DEFAULT_PEOPLE_SORT
  const peopleQ = (params.get('q') ?? '').slice(0, PEOPLE_SEARCH_MAX)
  const peoplePage = parsePage(params.get('page'))
  const libraryId = params.get('library')
  const userId = params.get('user')
  const browser = useMemo(() => browserZone(), [])
  const tzParam = params.get('tz')
  const tz = isZone(tzParam) ? tzParam : browser
  // Ranges start at midnight, so the query changes only when the day does; the clock is read once a minute.
  const now = useNow(60_000)
  const today = dayText(now, tz)
  const fallback = customDefaults(DEFAULT_RANGE, now, tz)
  const fromDay = parseDay(params.get('from')) ? params.get('from')! : fallback.from
  const toDay = parseDay(params.get('to')) ? params.get('to')! : fallback.to
  const filters = filtersOf({ range, from: fromDay, to: toDay }, now, libraryId, userId, tz)
  const { refresh, fetching } = useRefreshInsights()
  // "Refreshing…" answers the button; a tab that loads by itself (a new range) only dims its figures.
  const [refreshing, setRefreshing] = useState(false)
  const libraries = useLibraries().data?.items ?? []
  const users = useUsers().data ?? []
  const zones = useMemo(() => zoneChoices(browser), [browser])

  const update = (change: (next: URLSearchParams) => void) => setParams((p) => {
    const next = new URLSearchParams(p)
    change(next)
    return next
  }, { replace: true })
  const setOrDelete = (next: URLSearchParams, key: string, value: string | null) => {
    if (value === null) next.delete(key)
    else next.set(key, value)
  }
  const set = (key: string, value: string | null) => update((next) => setOrDelete(next, key, value))

  const chooseRange = (next: RangeId) => update((p) => {
    if (next === DEFAULT_RANGE) p.delete('range')
    else p.set('range', next)
    if (next === 'custom') {
      // Custom opens on the days of the range chosen before it.
      const days = customDefaults(range, now, tz)
      if (!parseDay(p.get('from'))) p.set('from', days.from)
      if (!parseDay(p.get('to'))) p.set('to', days.to)
    } else {
      p.delete('from')
      p.delete('to')
    }
  })
  const filtered = range !== DEFAULT_RANGE || tz !== browser || !!libraryId || !!userId
  const reset = () => update((p) => { for (const key of FILTER_KEYS) p.delete(key) })

  const library = libraries.find((l) => l.id === libraryId)
  const user = users.find((u) => u.id === userId)
  const userName = (u: (typeof users)[number]) => u.display_name || u.username
  // The button names only the place ("New York"), so the filter row fits on one line; the menu has the full names.
  const zoneValue = zoneName(tz).split('/').pop() ?? tz
  const props: TabProps = { filters, all: range === 'all' }
  const ids = lineTabIds('ins', tab)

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
            onQ: (q) => update((p) => { setOrDelete(p, 'q', q || null); p.delete('page') }),
            onSort: (next) => update((p) => { setOrDelete(p, 'sort', next === DEFAULT_PEOPLE_SORT ? null : next); p.delete('page') }),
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
        <LineTabs label="Insights" prefix="ins" tabs={TABS.map((t) => ({ id: t.id, label: t.label }))} value={tab} onChange={(id) => update((p) => {
          setOrDelete(p, 'tab', id === 'live' ? null : id)
          // The sort, the name search and the page belong to one tab: a new tab starts with its own.
          for (const key of TAB_KEYS) p.delete(key)
        })} />
        {!live && <Surface variant="panel" className="ins-filters" role="group" aria-label="Filters">
          <PresetGroup label="Range" options={RANGES} labels={RANGE_LABEL} value={range} onChange={chooseRange} />
          {range === 'custom' && (
            <div className="ins-days">
              <TextInput type="date" aria-label="First day" value={fromDay} max={toDay} onChange={(e) => { if (parseDay(e.target.value)) set('from', e.target.value) }} />
              <span aria-hidden="true">–</span>
              <TextInput type="date" aria-label="Last day" value={toDay} min={fromDay} max={today} onChange={(e) => { if (parseDay(e.target.value)) set('to', e.target.value) }} />
            </div>
          )}
          <div className="ins-selects">
            <Select
              name="Library"
              value={library?.name ?? (libraryId ? 'Unknown library' : 'All libraries')}
              items={[
                choice('All libraries', !libraryId, () => set('library', null)),
                ...libraries.map((l) => choice(l.name, l.id === libraryId, () => set('library', l.id))),
              ]}
            />
            <Select
              name="User"
              value={user ? userName(user) : userId ? 'Unknown user' : 'Everyone'}
              items={[
                choice('Everyone', !userId, () => set('user', null)),
                ...users.map((u) => choice(userName(u), u.id === userId, () => set('user', u.id))),
              ]}
            />
            <Select
              name="Time zone"
              value={zoneValue}
              items={[
                choice(`This browser (${zoneName(browser)})`, tz === browser, () => set('tz', null)),
                ...(browser === 'UTC' ? [] : [choice('UTC', tz === 'UTC', () => set('tz', 'UTC'))]),
                ...(tz !== browser && tz !== 'UTC' && !zones.common.includes(tz) && !zones.other.includes(tz) ? [choice(zoneName(tz), true, () => undefined)] : []),
                { group: 'Common time zones' },
                ...zones.common.map((z) => choice(zoneName(z), z === tz, () => set('tz', z))),
                ...(zones.other.length > 0 ? [{ group: 'All time zones' }, ...zones.other.map((z) => choice(zoneName(z), z === tz, () => set('tz', z)))] : []),
              ]}
            />
          </div>
        </Surface>}
        <div className="ins-panel" role="tabpanel" id={ids.panel} aria-labelledby={ids.tab}>
          {body()}
        </div>
      </div>
    </div>
  )
}
