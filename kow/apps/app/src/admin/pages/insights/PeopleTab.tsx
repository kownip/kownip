import { useMemo, useState } from 'react'
import { Avatar, Pill, Tile, TextInput, useNow } from '@kow/shared'
import { useInsightsPeople } from '../../api/queries/insights'
import { DataTable, type DataTableColumn } from '../../components/DataTable'
import { Pagination } from '../../components/Pagination'
import { localStorageTablePrefs, useTablePrefs } from '../../components/tablePrefs'
import { when } from '../librariesModel'
import { useOpenPerson } from './detailContext'
import { Card, CardEmpty, Kpis, TabBody, TitleLink, type TabProps } from './InsightsParts'
import { count, formatDuration, formatShare, plural } from './insightsModel'
import { PEOPLE_PAGE_SIZE, PEOPLE_SORT_VALUE, viewPeople, type PeopleSort, type PeopleSortId, type Person } from './peopleModel'

const TABLE_STORE = localStorageTablePrefs('kow.admin.insights.people.table')

/** Who watched in the range: one row per person, most watch time first. The search, the sort and the paging run in the
    browser on the list moss sent (`viewPeople`). */
export function PeopleTab({ filters, all }: TabProps) {
  const query = useInsightsPeople(filters)
  const openPerson = useOpenPerson()
  const now = useNow()
  const prefs = useTablePrefs(TABLE_STORE, [])
  const [search, setSearch] = useState('')
  const [sort, setSort] = useState<PeopleSort>({ id: 'watch', dir: 'desc' })
  const [page, setPage] = useState(0)

  const columns = useMemo<DataTableColumn<Person, PeopleSortId | 'top'>[]>(() => [
    {
      id: 'name', header: 'Person', hideable: false, label: false, minWidth: 180, sortValue: PEOPLE_SORT_VALUE.name,
      render: (u) => (
        <span className="ins-person-cell">
          <Avatar name={u.name} />
          <span className="ins-person-name">{u.name}</span>
          {u.live && <Pill tone="positive">Live</Pill>}
        </span>
      ),
    },
    { id: 'plays', header: 'Plays', numeric: true, defaultWidth: 90, sortValue: PEOPLE_SORT_VALUE.plays, render: (u) => count(u.plays) },
    { id: 'watch', header: 'Watch time', numeric: true, defaultWidth: 120, sortValue: PEOPLE_SORT_VALUE.watch, render: (u) => formatDuration(u.watch_ms) },
    {
      id: 'direct', header: 'Direct play', numeric: true, defaultWidth: 110, sortValue: PEOPLE_SORT_VALUE.direct,
      headerTitle: 'The share of this person\'s plays sent as the file is, without a transcode', render: (u) => formatShare(u.direct_pct / 100),
    },
    {
      id: 'finished', header: 'Finished', numeric: true, defaultWidth: 100, sortValue: PEOPLE_SORT_VALUE.finished,
      headerTitle: 'The share of this person\'s plays that were watched to the end', render: (u) => formatShare(u.completed_pct / 100),
    },
    { id: 'top', header: 'Watched most', defaultWidth: 220, render: (u) => (u.top_title ? <TitleLink title={u.top_title} /> : '—') },
    {
      id: 'seen', header: 'Last seen', numeric: true, defaultWidth: 150, cellClassName: 'dim', sortValue: PEOPLE_SORT_VALUE.seen,
      render: (u) => <time dateTime={u.last_seen_at}>{when(u.last_seen_at, now)}</time>,
    },
  ], [now])

  return (
    <TabBody query={query} what="the people figures" all={all}>
      {({ summary, users }) => {
        const view = viewPeople(users, { search, sort, page, size: PEOPLE_PAGE_SIZE })
        const searching = search.trim() !== ''
        return (
          <>
            <Kpis about="People who played something in this range.">
              <Tile label="Active people" value={count(summary.active_users)} />
              <Tile label="Plays" value={count(summary.plays)} />
              <Tile label="Watch time" value={formatDuration(summary.watch_ms)} />
            </Kpis>
            <Card
              title="People"
              about="Each person's plays and watch time. Click a person for their figures. Click a column to sort by it. Direct play is the share of plays sent as the file is, without a transcode. Live means the person is watching now."
              actions={
                <TextInput
                  type="search"
                  aria-label="Search people by name"
                  placeholder="Search by name"
                  value={search}
                  onChange={(e) => { setSearch(e.target.value); setPage(0) }}
                />
              }
            >
              {users.length === 0 ? (
                <CardEmpty>Nobody played anything in this range.</CardEmpty>
              ) : view.total === 0 ? (
                <CardEmpty>{`No person's name contains "${search.trim()}".`}</CardEmpty>
              ) : (
                <>
                  <p className="ins-count" role="status">
                    {searching ? `${plural(view.total, 'person', 'people')} match "${search.trim()}"` : plural(view.total, 'person', 'people')}
                  </p>
                  <DataTable
                    className="ins-table dt-flat"
                    label="People by plays and watch time"
                    rows={view.rows}
                    columns={columns}
                    rowKey={(u) => u.id}
                    sort={sort}
                    onSortChange={(next) => { setSort({ id: next.id as PeopleSortId, dir: next.dir }); setPage(0) }}
                    prefs={prefs}
                    plainClickOpens={!!openPerson}
                    onRowOpen={openPerson}
                  />
                  <Pagination
                    label="People pages"
                    page={view.page + 1}
                    pages={view.pages}
                    hasPrev={view.page > 0}
                    hasNext={view.page < view.pages - 1}
                    onPrev={() => setPage(view.page - 1)}
                    onNext={() => setPage(view.page + 1)}
                  />
                </>
              )}
            </Card>
          </>
        )
      }}
    </TabBody>
  )
}
