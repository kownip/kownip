import { useId } from 'react'
import { EmptyState, useNow } from '@kow/shared'
import type { UsenetSnapshot, UsenetStream } from '../../api/queries/downloader'
import { DataTable, type DataTableColumn } from '../../components/DataTable'
import { useTablePrefs } from '../../components/tablePrefs'
import { bytes, duration, shortDate } from '../acquisition/queueModel'
import { DOWNLOADER_STREAMS_TABLE } from '../acquisition/tables'
import { QueueTab } from './QueueTab'
import { openSeconds, orderedStreams, rate } from './downloaderModel'

type Column = 'name' | 'open' | 'read' | 'speed'

/** An on-demand downloader's open streams, the one reading now first, and under them the checks of releases kownip
    grabbed, while there are any. `job` is a check a link named. */
export function StreamsTab({ usenet: u, client, job }: { usenet: UsenetSnapshot; client: string; job?: string }) {
  const prefs = useTablePrefs(DOWNLOADER_STREAMS_TABLE, [])
  const now = useNow(1000)
  const checksId = useId()
  const streams = orderedStreams(u.streams)

  const columns: DataTableColumn<UsenetStream & { key: string }, Column>[] = [
    {
      id: 'name', header: 'Name', hideable: false, minWidth: 200, cellClassName: 'dlr-name', label: false,
      render: (s) => <span className="dl-t1">{s.name}{s.readers > 1 && <span className="dlr-readers"> · {s.readers} readers</span>}</span>,
      cellTitle: (s) => s.name,
      sortValue: (s) => s.name.toLowerCase(),
    },
    {
      id: 'open', header: 'Open for', numeric: true, defaultWidth: 104, minWidth: 90, cellClassName: 'dlr-num', label: 'Open for',
      render: (s) => duration(openSeconds(s, now)),
      cellTitle: (s) => `Opened ${shortDate(s.opened_at, now)}`,
      sortValue: (s) => openSeconds(s, now),
    },
    {
      id: 'read', header: 'Read', numeric: true, defaultWidth: 104, minWidth: 90, cellClassName: 'dlr-num', label: 'Read',
      render: (s) => bytes(s.bytes_read),
      sortValue: (s) => s.bytes_read,
    },
    {
      id: 'speed', header: 'Speed', numeric: true, defaultWidth: 104, minWidth: 90, cellClassName: 'dlr-num', label: 'Speed',
      render: (s) => (s.rate_bytes_per_second > 0 ? rate(s.rate_bytes_per_second) : <span className="dlr-dash">Idle</span>),
      sortValue: (s) => s.rate_bytes_per_second,
    },
  ]

  return (
    <>
      {streams.length === 0 ? (
        <EmptyState className="acq-empty dlr-empty" fill={false}>Nothing is playing. A file that plays from this downloader shows here while a player reads it.</EmptyState>
      ) : (
        <DataTable
          className="dl-table dt-flat dlr-table dlr-streams"
          rows={streams}
          columns={columns}
          rowKey={(s) => s.key}
          label="Streams"
          prefs={prefs}
          fit
        />
      )}
      {(u.jobs.length > 0 || job) && (
        <section className="dlr-checks" aria-labelledby={checksId}>
          <h3 id={checksId} className="kow-set-group-title">Checks</h3>
          <QueueTab usenet={u} client={client} job={job} label="Checks"
            empty="Nothing is being checked. A release that kownip grabs is checked here before its files are added to the library." />
        </section>
      )}
    </>
  )
}
