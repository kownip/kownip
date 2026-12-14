import { Avatar, Pill, Tile, useNow } from '@kow/shared'
import { useInsightsPeople } from '../../api/queries/insights'
import { Rows } from '../../components/Rows'
import { when } from '../librariesModel'
import { Card, CardEmpty, Item, Kpis, TabBody, TitleLink, type TabProps } from './InsightsParts'
import { count, formatDuration, formatShare } from './insightsModel'

/** Who watched in the range: one row per person, most watch time first. */
export function PeopleTab({ filters, all }: TabProps) {
  const query = useInsightsPeople(filters)
  const now = useNow()
  return (
    <TabBody query={query} what="the people figures" all={all}>
      {({ summary, users }) => (
        <>
          <Kpis about="People who played something in this range.">
            <Tile label="Active people" value={count(summary.active_users)} />
            <Tile label="Plays" value={count(summary.plays)} />
            <Tile label="Watch time" value={formatDuration(summary.watch_ms)} />
          </Kpis>
          <Card
            title="People"
            about="Each person's plays and watch time, most watch time first. Direct is the share of plays sent as the file is, without a transcode. Live means the person is watching now."
          >
            {users.length === 0 ? (
              <CardEmpty>Nobody played anything in this range.</CardEmpty>
            ) : (
              <Rows label="People by watch time">
                {users.map((u) => (
                  <Item
                    key={u.id}
                    className="ins-person"
                    icon={<Avatar name={u.name} />}
                    name={u.name}
                    badge={u.live ? <Pill tone="positive">Live</Pill> : undefined}
                    desc={`${count(u.plays)} ${u.plays === 1 ? 'play' : 'plays'} · ${formatShare(u.direct_pct / 100)} direct · ${formatShare(u.completed_pct / 100)} finished`}
                    details={u.top_title ? <>Watched most: <TitleLink title={u.top_title} /></> : undefined}
                    meta={<>Last seen <time dateTime={u.last_seen_at}>{when(u.last_seen_at, now)}</time></>}
                    end={<span className="ins-value"><span className="ins-sr">Watch time </span>{formatDuration(u.watch_ms)}</span>}
                  />
                ))}
              </Rows>
            )}
          </Card>
        </>
      )}
    </TabBody>
  )
}
