import { Pill, Tile } from '@kow/shared'
import { useInsightsProblems } from '../../api/queries/insights'
import { BarList, LineChart } from '../../components/charts'
import { Rows } from '../../components/Rows'
import { Link } from '../../router'
import { Card, CardEmpty, Item, Kpis, TabBody, type TabProps } from './InsightsParts'
import { BUCKET_WORD, bucketNames, count, countTick, momentText, plural, shareOf, sinceHistory } from './insightsModel'

/** What went wrong: the issues people reported, and the playback sessions that never got a picture. */
export function ProblemsTab({ filters, all }: TabProps) {
  const query = useInsightsProblems(filters)
  return (
    <TabBody query={query} what="the problem figures" all={all}>
      {(data) => {
        const { summary, range } = data
        const names = bucketNames(range)
        const per = BUCKET_WORD[range.bucket].toLowerCase()
        const buckets = sinceHistory(data.series, (b) => b.start, range, all)
        return (
          <>
            <Kpis about="An issue is an error a person sent from the app. A failed start is a playback session that ended before the server sent any media, so the player never showed a picture.">
              <Tile label="Issues reported" value={count(summary.reported)} />
              <Tile label="Open issues" value={count(summary.open)} note="Of the issues reported in this range" />
              <Tile
                label="Failed starts"
                value={count(summary.failed_starts)}
                note={`${shareOf(summary.failed_starts, summary.sessions)} of ${plural(summary.sessions, 'session', 'sessions')}`}
              />
            </Kpis>
            <Card title="Over time" about={`Issues reported and failed starts per ${per}. Reported issues do not follow the library filter.`}>
              <LineChart
                label={`Issues reported and failed starts per ${per}`}
                category={BUCKET_WORD[range.bucket]}
                series={[{ id: 'reported', name: 'Issues reported', color: '1' }, { id: 'failed', name: 'Failed starts', color: '2' }]}
                points={buckets.map((b) => ({ key: b.start, label: names.short(b.start), long: names.long(b.start), values: [b.reported, b.failed_starts] }))}
                format={count}
                tick={countTick}
                empty="No issue was reported and no playback failed to start in this range."
              />
            </Card>
            <Card title="Issues by code" about="Reported issues per error code, most first.">
              <BarList
                label="Reported issues by error code"
                ordered
                items={data.codes.map((c) => ({ key: c.name, name: <span className="ins-mono">{c.name}</span>, value: c.count, display: `${count(c.count)} ${c.count === 1 ? 'issue' : 'issues'}` }))}
                empty="Nobody reported an issue in this range."
              />
            </Card>
            <Card
              title="Recent issues"
              about="The 10 newest issues reported in this range. Open the Issues page to read a report and resolve it."
              actions={data.recent.length > 0 ? <Link className="ins-more" to="/issues">All issues</Link> : undefined}
            >
              {data.recent.length === 0 ? (
                <CardEmpty>Nobody reported an issue in this range.</CardEmpty>
              ) : (
                <Rows label="Recent issues">
                  {data.recent.map((i) => (
                    <Item
                      key={i.id}
                      name={<Link className="ins-link" to="/issues">{i.title}</Link>}
                      desc={<><span className="ins-mono">{i.code}</span> · sent by {i.reporter}</>}
                      meta={<time dateTime={i.created_at}>{momentText(i.created_at)}</time>}
                      end={<Pill tone={i.status === 'open' ? 'warning' : 'positive'}>{i.status === 'open' ? 'Open' : 'Resolved'}</Pill>}
                    />
                  ))}
                </Rows>
              )}
            </Card>
            <Card title="Recent failed starts" about="The 10 newest playback sessions in this range that ended before the server sent any media.">
              {data.failed_starts.length === 0 ? (
                <CardEmpty>Every playback in this range started.</CardEmpty>
              ) : (
                <Rows label="Recent failed starts">
                  {data.failed_starts.map((f) => (
                    <Item
                      key={`${f.started_at}-${f.user}-${f.title}`}
                      name={f.title}
                      desc={`${f.user} · ${f.client_name}`}
                      meta={<time dateTime={f.started_at}>{momentText(f.started_at)}</time>}
                      end={<Pill>{f.mode === 'remux' ? 'Direct play' : 'Transcode'}</Pill>}
                    />
                  ))}
                </Rows>
              )}
            </Card>
          </>
        )
      }}
    </TabBody>
  )
}
