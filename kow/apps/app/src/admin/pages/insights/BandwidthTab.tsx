import { useState } from 'react'
import { Segmented, Tile } from '@kow/shared'
import { useInsightsBandwidth } from '../../api/queries/insights'
import { BarList, ColumnChart, niceTicks } from '../../components/charts'
import { formatBytes } from '../librariesModel'
import { Card, Kpis, TabBody, type TabProps } from './InsightsParts'
import { utcDay } from './insightsModel'

type Measure = 'bytes' | 'speed'
const MEASURE_LABEL: Record<Measure, string> = { bytes: 'Data sent', speed: 'Peak speed' }

const speed = (bytesPerS: number) => `${formatBytes(bytesPerS)}/s`

/** Round axis values in powers of 1024 (1 GB, 2 GB, …), so the labels that formatBytes writes are round too. */
function byteTicks(max: number): number[] {
  const unit = 1024 ** Math.max(0, Math.floor(Math.log(Math.max(1, max)) / Math.log(1024)))
  return niceTicks(max / unit).map((t) => t * unit)
}

/** What the server sent: media bytes per UTC day and the day's fastest moment, and who received the most. */
export function BandwidthTab({ filters, all }: TabProps) {
  const query = useInsightsBandwidth(filters)
  const [measure, setMeasure] = useState<Measure>('bytes')
  return (
    <TabBody query={query} what="the bandwidth figures" all={all}>
      {({ summary, days, users }) => (
        <>
          <Kpis about="Media bytes the server sent to players, from its daily record. These figures count the whole server: the library and user filters do not apply.">
            <Tile label="Data sent" value={formatBytes(summary.bytes)} />
            <Tile label="Daily average" value={formatBytes(summary.daily_avg_bytes)} note={`Over ${days.length.toLocaleString()} ${days.length === 1 ? 'day' : 'days'} with a record`} />
            <Tile
              label="Peak speed"
              value={speed(summary.peak_bytes_per_s)}
              note={summary.peak_day ? `On ${utcDay.long(summary.peak_day)}` : 'No peak recorded in this range'}
            />
          </Kpis>
          <Card
            title="Per day"
            about="Data sent on each day (UTC), or the fastest the server sent that day. The speed is read every 10 seconds, so a shorter burst can be missed. Whole server."
            actions={<Segmented label="Measure" options={['bytes', 'speed']} labels={MEASURE_LABEL} value={measure} onChange={(v) => setMeasure(v as Measure)} />}
          >
            <ColumnChart
              label={measure === 'bytes' ? 'Data sent per day, whole server' : 'Peak send speed per day, whole server'}
              category="Day"
              series={[{ id: measure, name: MEASURE_LABEL[measure], color: 'accent' }]}
              columns={days.map((d) => ({
                key: d.day,
                label: utcDay.short(d.day),
                long: utcDay.long(d.day),
                values: [measure === 'bytes' ? d.bytes : d.peak_bytes_per_s],
              }))}
              format={measure === 'bytes' ? formatBytes : speed}
              tick={(v) => (v === 0 ? '0' : measure === 'bytes' ? formatBytes(v) : speed(v)).replace('.0 ', ' ')}
              ticks={byteTicks}
              empty="The server recorded no data sent in this range."
            />
          </Card>
          <Card title="Data per person" about="The media bytes each person's players received in this range, most first, at most 10. This list follows the filters.">
            <BarList
              label="Data received per person"
              ordered
              items={users.map((u) => ({ key: u.id, name: u.name, value: u.bytes, display: formatBytes(u.bytes) }))}
              empty="Nobody received any data in this range."
            />
          </Card>
        </>
      )}
    </TabBody>
  )
}
