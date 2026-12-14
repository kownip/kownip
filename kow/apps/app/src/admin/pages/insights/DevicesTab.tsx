import { Tile, useNow } from '@kow/shared'
import { useInsightsDevices } from '../../api/queries/insights'
import { BarList } from '../../components/charts'
import { when } from '../librariesModel'
import { Card, Kpis, Pair, TabBody, type TabProps } from './InsightsParts'
import { count, shareOf } from './insightsModel'

const sessions = (n: number) => `${count(n)} ${n === 1 ? 'session' : 'sessions'}`
const transcoded = (part: number, whole: number) => `${count(part)} transcoded (${shareOf(part, whole)})`

/** How sessions were delivered: direct play against transcode, why they transcoded, and on what. Everything here
    counts sessions, not plays. */
export function DevicesTab({ filters, all }: TabProps) {
  const query = useInsightsDevices(filters)
  const now = useNow()
  return (
    <TabBody query={query} what="the device figures" all={all}>
      {(data) => {
        const { summary } = data
        return (
          <>
            <Kpis about="A session is one player that opened a title. Direct play sends the file as it is; transcode converts it on the server, which costs processor time.">
              <Tile label="Sessions" value={count(summary.sessions)} />
              <Tile label="Direct play" value={shareOf(summary.direct, summary.sessions)} note={sessions(summary.direct)} />
              <Tile label="Transcode" value={shareOf(summary.transcode, summary.sessions)} note={sessions(summary.transcode)} />
            </Kpis>
            <Pair>
              <Card title="Transcode reasons" about="Why the server converted a stream instead of sending the file, most sessions first.">
                <BarList
                  label="Transcode reasons by sessions"
                  ordered
                  items={data.reasons.map((r) => ({ key: r.name, name: r.name, value: r.count, display: sessions(r.count) }))}
                  empty="No session transcoded in this range."
                />
              </Card>
              <Card title="Clients" about="The apps and browsers that played, most sessions first, at most 20.">
                <BarList
                  label="Clients by sessions"
                  ordered
                  items={data.clients.map((c) => ({
                    key: c.name,
                    name: c.name,
                    value: c.sessions,
                    display: sessions(c.sessions),
                    detail: `${transcoded(c.transcode, c.sessions)} · last seen ${when(c.last_seen_at, now)}`,
                  }))}
                  empty="No client played anything in this range."
                />
              </Card>
            </Pair>
            <Pair>
              <Card title="Resolution" about="The picture size of the source files that played, largest first.">
                <BarList
                  label="Sessions by source resolution"
                  items={data.resolutions.map((r) => ({ key: r.name, name: r.name, value: r.sessions, display: sessions(r.sessions), detail: transcoded(r.transcode, r.sessions) }))}
                  empty="No session in this range."
                />
              </Card>
              <Card title="Video codec" about="The video codec of the source files that played, most sessions first.">
                <BarList
                  label="Sessions by source video codec"
                  ordered
                  items={data.codecs.map((c) => ({ key: c.name, name: c.name, value: c.sessions, display: sessions(c.sessions), detail: transcoded(c.transcode, c.sessions) }))}
                  empty="No session in this range."
                />
              </Card>
            </Pair>
          </>
        )
      }}
    </TabBody>
  )
}
