import { useMemo, useState } from 'react'
import { ErrorPanel, Pill, Select, SkeletonBar, useNow } from '@kow/shared'
import { useInsightsHistory, useInsightsPerson, type InsightsHistoryItem } from '../../api/queries/insights'
import { useUserAddresses } from '../../api/queries/users'
import { DataTable, type DataTableColumn } from '../../components/DataTable'
import { Pagination } from '../../components/Pagination'
import { Rows } from '../../components/Rows'
import { localStorageTablePrefs, useTablePrefs } from '../../components/tablePrefs'
import { Link } from '../../router'
import { CLIENT_UNKNOWN, HISTORY_PAGE_SIZE, playedText } from '../insights/historyModel'
import { endReasonText, methodText } from '../insights/deliveryModel'
import { choice } from '../insights/InsightsFilterBar'
import { Card, CardEmpty, Item, Pair, TitleLink } from '../insights/InsightsParts'
import {
  RANGE_MENU_LABEL, browserZone, filtersOf, formatDuration, formatShare, momentText, plural, type RangeId,
} from '../insights/insightsModel'
import type { UserTabProps } from './userTabs'
import './ActivityTab.css'

const TABLE_STORE = localStorageTablePrefs('kow.admin.user.activity.table')

/** The ranges this tab offers. */
const ACTIVITY_RANGES = ['30d', '90d', '1y', 'all'] as const satisfies readonly RangeId[]
type ActivityRange = (typeof ACTIVITY_RANGES)[number]

/** A user's play history, the clients they used in a range and the addresses they came from. */
export function ActivityTab({ user }: UserTabProps) {
  const [range, setRange] = useState<ActivityRange>('30d')
  const tz = useMemo(() => browserZone(), [])
  // Ranges start at midnight, so the filters (and the query key) change only when the day does.
  const now = useNow(60_000)
  const filters = filtersOf({ range }, now, null, null, tz)
  const query = { ...filters, user_id: user.id }

  // The cursor of each page after the first. A new range starts again at page 1.
  const key = JSON.stringify(query)
  const [trailed, setTrailed] = useState<{ key: string; trail: string[] }>({ key, trail: [] })
  const trail = trailed.key === key ? trailed.trail : []
  const go = (next: string[]) => setTrailed({ key, trail: next })

  const history = useInsightsHistory(query, trail.at(-1), HISTORY_PAGE_SIZE)
  const person = useInsightsPerson(user.id, filters)
  const addresses = useUserAddresses(user.id)
  const prefs = useTablePrefs(TABLE_STORE, [])

  const columns = useMemo<DataTableColumn<InsightsHistoryItem>[]>(() => [
    {
      id: 'title', header: 'Title', hideable: false, minWidth: 180,
      render: (s) => {
        const played = playedText(s)
        return (
          <span className="ins-live-playback">
            <span>{s.title ? <TitleLink title={s.title} /> : <span className="ins-muted">{played.name}</span>}</span>
            {played.episode && <span className="ins-muted">{played.episode}</span>}
          </span>
        )
      },
    },
    {
      id: 'started', header: 'Started', numeric: true, defaultWidth: 180, cellClassName: 'dim',
      render: (s) => <time dateTime={s.started_at}>{momentText(s.started_at, tz)}</time>,
    },
    {
      id: 'watch', header: 'Watch time', numeric: true, defaultWidth: 100,
      headerTitle: 'How far the picture moved forward in this session',
      render: (s) => formatDuration(s.watch_ms),
    },
    {
      id: 'method', header: 'Method', defaultWidth: 130,
      render: (s) => (
        <span className="ins-live-playback">
          <span>{methodText(s.play_method)}</span>
          {s.transcode_reason && <span className="ins-muted">{`Because ${s.transcode_reason}`}</span>}
        </span>
      ),
    },
    {
      id: 'client', header: 'Client', defaultWidth: 190,
      render: (s) => (
        <span className="ins-live-playback">
          <span>{s.client_name || CLIENT_UNKNOWN}</span>
          {s.client_version && <span className="ins-muted">{`Version ${s.client_version}`}</span>}
        </span>
      ),
    },
    {
      id: 'result', header: 'Completion', defaultWidth: 150,
      headerTitle: 'If the person finished the title, and why the session closed',
      render: (s) => (
        <span className="ins-live-playback">
          <span>{s.ended_at === null ? <Pill tone="positive">Watching now</Pill> : s.completed ? <Pill>Finished</Pill> : 'Not finished'}</span>
          {s.ended_at !== null && <span className="ins-muted">{endReasonText(s.end_reason)}</span>}
        </span>
      ),
    },
  ], [tz])

  const rangeMenu = (
    <>
      <Select
        name="Range"
        value={RANGE_MENU_LABEL[range]}
        items={ACTIVITY_RANGES.map((r) => choice(RANGE_MENU_LABEL[r], r === range, () => setRange(r)))}
      />
      <Link className="btn" to={`/playback?user=${encodeURIComponent(user.id)}`}>Open in Playback</Link>
    </>
  )

  return (
    <div className="usr-activity">
      <Card
        title="Watch history"
        about={`The playback sessions of ${user.display_name} that started in this range, newest first.`}
        actions={rangeMenu}
      >
        {history.isPending ? (
          <div role="status" aria-label="Loading the watch history" aria-busy="true" className="usr-sk">
            {Array.from({ length: 4 }, (_, i) => <SkeletonBar key={i} className="ins-sk-line" />)}
          </div>
        ) : history.isError ? (
          <ErrorPanel error={history.error} title="Could not load the watch history" onRetry={() => void history.refetch()} />
        ) : (
          <>
            {history.data.items.length === 0 ? (
              <CardEmpty>{trail.length > 0 ? 'This page has no sessions.' : 'No playback session started in this range.'}</CardEmpty>
            ) : (
              <>
                <p className="ins-count" role="status">{`${plural(history.data.items.length, 'session', 'sessions')} on this page`}</p>
                <DataTable
                  className="ins-table dt-flat"
                  label="Playback sessions, newest first"
                  rows={history.data.items}
                  columns={columns}
                  rowKey={(s) => s.session_id}
                  prefs={prefs}
                />
              </>
            )}
            {(trail.length > 0 || history.data.next_cursor !== null) && (
              <Pagination
                label="Watch history pages"
                page={trail.length + 1}
                hasPrev={trail.length > 0}
                hasNext={history.data.next_cursor !== null}
                busy={history.isPlaceholderData}
                onPrev={() => go(trail.slice(0, -1))}
                onNext={() => history.data.next_cursor !== null && go([...trail, history.data.next_cursor])}
              />
            )}
          </>
        )}
      </Card>
      <Pair>
        <Card title="Devices" about="The apps and browsers this user played with in the range above, most sessions first.">
          {person.isPending ? (
            <div role="status" aria-label="Loading the devices" aria-busy="true" className="usr-sk">
              <SkeletonBar className="ins-sk-line" />
              <SkeletonBar className="ins-sk-line" />
            </div>
          ) : person.isError ? (
            <ErrorPanel error={person.error} title="Could not load the devices" onRetry={() => void person.refetch()} />
          ) : person.data.clients.length === 0 ? (
            <CardEmpty>No client played anything in this range.</CardEmpty>
          ) : (
            <Rows label="Devices">
              {person.data.clients.map((c) => (
                <Item
                  key={c.name}
                  name={c.name || CLIENT_UNKNOWN}
                  desc={`${formatShare(c.direct_pct / 100)} direct play`}
                  end={plural(c.sessions, 'session', 'sessions')}
                />
              ))}
            </Rows>
          )}
        </Card>
        <Card title="IP addresses" about="Where this user played from, over the whole history, latest first.">
          {addresses.isPending ? (
            <div role="status" aria-label="Loading the addresses" aria-busy="true" className="usr-sk">
              <SkeletonBar className="ins-sk-line" />
              <SkeletonBar className="ins-sk-line" />
            </div>
          ) : addresses.isError ? (
            <ErrorPanel error={addresses.error} title="Could not load the addresses" onRetry={() => void addresses.refetch()} />
          ) : addresses.data.length === 0 ? (
            <CardEmpty>No playback session has been recorded for this user.</CardEmpty>
          ) : (
            <Rows label="IP addresses">
              {addresses.data.map((a) => (
                <Item
                  key={a.address}
                  name={<span className="mono usr-address">{a.address}</span>}
                  badge={<Pill tone={a.remote ? 'warning' : 'neutral'}>{a.remote ? 'Remote' : 'Local'}</Pill>}
                  desc={`${a.client_name || CLIENT_UNKNOWN} · ${plural(a.sessions, 'session', 'sessions')}`}
                  meta={`First seen ${momentText(a.first_seen_at, tz)} · last seen ${momentText(a.last_seen_at, tz)}`}
                />
              ))}
            </Rows>
          )}
        </Card>
      </Pair>
    </div>
  )
}
