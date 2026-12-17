import '../AcquisitionDownloads.css'
import { ErrorPanel, EmptyState } from '@kow/shared'
import { useDownloadQueue, type QueueEntry } from '../../api/queries/downloads'
import { DataTable, type DataTableColumn } from '../../components/DataTable'
import { useTablePrefs } from '../../components/tablePrefs'
import { QUEUE_TABLE } from './tables'
import { useQueueRemove } from './useQueueRemove'
import { bytes, episodeLabel, episodeSort, queueSummary, rate, statusWord, targetTitle } from './queueModel'
import { ACT_COLUMN, EPISODE_COLUMN, EpisodeCell, FORMATS_COLUMN, FormatsCell, Part, QUALITY_COLUMN, QualityCell, STATUS_WIDTH, QueueActions, QueueStatusCell, Summary, TITLE_COLUMN, TitleCell, formatScore, formatsTitle } from './DownloadCells'

type QueueColumn = 'title' | 'episode' | 'quality' | 'formats' | 'status' | 'act'

/** The open downloads, with what each client says now, and a summary line over them. */
export function QueuePanel() {
  const queueQ = useDownloadQueue()
  const prefs = useTablePrefs(QUEUE_TABLE, [])
  const removal = useQueueRemove()
  const items = queueQ.data?.items ?? []
  const sum = queueSummary(items)

  const columns: DataTableColumn<QueueEntry, QueueColumn>[] = [
    { ...TITLE_COLUMN, render: (e) => <TitleCell g={e} />, cellTitle: (e) => e.release_title, sortValue: (e) => targetTitle(e).toLowerCase() },
    { ...EPISODE_COLUMN, render: (e) => <EpisodeCell target={e.target} />, cellTitle: (e) => episodeLabel(e.target)?.sub, sortValue: (e) => episodeSort(e.target) },
    { ...QUALITY_COLUMN, render: (e) => <QualityCell g={e} />, cellTitle: (e) => e.quality_name ?? e.quality ?? undefined, sortValue: (e) => e.quality_name ?? e.quality ?? '' },
    { ...FORMATS_COLUMN, render: (e) => <FormatsCell g={e} />, cellTitle: (e) => formatsTitle(e), sortValue: (e) => formatScore(e) },
    {
      id: 'status',
      header: 'Status',
      defaultWidth: STATUS_WIDTH,
      cellClassName: 'dl-status',
      label: false,
      render: (e) => <QueueStatusCell entry={e} />,
      cellTitle: (e) => (e.state === 'import_failed' ? e.message : null) ?? e.client_error ?? e.live?.message ?? e.message ?? undefined,
      sortValue: (e) => statusWord(e),
    },
    { ...ACT_COLUMN, defaultWidth: 164, render: (e) => <QueueActions entry={e} onRemove={removal.ask} /> },
  ]

  return (
    <>
      {queueQ.isError && !queueQ.data ? (
        <ErrorPanel error={queueQ.error} title="Couldn't load the queue" onRetry={() => void queueQ.refetch()} />
      ) : items.length === 0 && !queueQ.isPending ? (
        <EmptyState className="acq-empty">Nothing is downloading.</EmptyState>
      ) : (
        <>
          {items.length > 0 && (
            <Summary>
              <Part n={sum.total}> in the queue</Part>
              {sum.downloading > 0 && <Part n={sum.downloading}> downloading</Part>}
              {sum.needsYou > 0 && <Part n={sum.needsYou} tone="negative"> needs you</Part>}
              {sum.bytesLeft > 0 && <Part n={bytes(sum.bytesLeft)}> left</Part>}
              {sum.rate > 0 && <Part n={rate(sum.rate)} />}
            </Summary>
          )}
          <DataTable className="dl-table dt-flat" rows={items} columns={columns} rowKey={(e) => e.id} label="Queue" prefs={prefs} pageSize={50} loading={queueQ.isPending} />
        </>
      )}
      {removal.dialog}
    </>
  )
}
