import '../AcquisitionDownloads.css'
import { ErrorPanel, useErrorToast, useToast, EmptyState } from '@kow/shared'
import { useHistory, useBlocklist, useDeleteBlocked, type Grab } from '../../api/queries/downloads'
import { DataTable, type DataTableColumn } from '../../components/DataTable'
import { useTablePrefs } from '../../components/tablePrefs'
import { episodeLabel, episodeSort, historySummary, shortDate, targetTitle, when } from './queueModel'
import { BLOCKED_TABLE, HISTORY_TABLE } from './tables'
import { EPISODE_COLUMN, EpisodeCell, FORMATS_COLUMN, FormatsCell, Part, QUALITY_COLUMN, QualityCell, Summary, TITLE_COLUMN, TitleCell, formatScore, formatsTitle } from './DownloadCells'

const RESULT_LABEL: Record<string, string> = {
  imported: 'Imported',
  import_failed: 'Import failed',
  failed: 'Failed',
  lost: 'Lost',
  removed: 'Removed',
}

/** The pill tone of a finished download. */
const RESULT_TONE: Record<string, string> = {
  imported: 'positive',
  import_failed: 'negative',
  failed: 'negative',
  lost: 'warning',
  removed: 'neutral',
}

/** The Grabbed cell: the short date, then the client, faint. */
export const GRABBED_COLUMN: DataTableColumn<Grab, 'when'> = {
  id: 'when',
  header: 'Grabbed',
  defaultWidth: 172,
  cellClassName: 'dl-when',
  label: false,
  render: (g) => (
    <>
      <span className="dl-t1 dl-date">{shortDate(g.created_at)}</span>
      <span className="dl-t2">{g.client_name}</span>
    </>
  ),
  cellTitle: (g) => when(g.created_at),
  sortValue: (g) => g.created_at,
}

type HistoryColumn = 'title' | 'episode' | 'quality' | 'formats' | 'result' | 'when'

/** The finished downloads, newest first, with a summary line over them. A button loads the older ones. */
export function HistoryPanel() {
  const historyQ = useHistory()
  const prefs = useTablePrefs(HISTORY_TABLE, [])
  const items: Grab[] = historyQ.data?.pages.flatMap((p) => p.items) ?? []
  const sum = historySummary(items)
  const columns: DataTableColumn<Grab, HistoryColumn>[] = [
    { ...TITLE_COLUMN, render: (g) => <TitleCell g={g} />, cellTitle: (g) => g.release_title, sortValue: (g) => targetTitle(g).toLowerCase() },
    { ...EPISODE_COLUMN, render: (g) => <EpisodeCell target={g.target} />, cellTitle: (g) => episodeLabel(g.target)?.sub, sortValue: (g) => episodeSort(g.target) },
    { ...QUALITY_COLUMN, render: (g) => <QualityCell g={g} />, cellTitle: (g) => g.quality_name ?? g.quality ?? undefined, sortValue: (g) => g.quality_name ?? g.quality ?? '' },
    { ...FORMATS_COLUMN, render: (g) => <FormatsCell g={g} />, cellTitle: (g) => formatsTitle(g), sortValue: (g) => formatScore(g) },
    {
      id: 'result',
      header: 'Result',
      defaultWidth: 200,
      cellClassName: 'dl-result',
      label: false,
      render: (g) => (
        <>
          <span className={`pill ${RESULT_TONE[g.state] ?? 'neutral'}`}>{RESULT_LABEL[g.state] ?? g.state}</span>
          {g.message && <span className="dl-t2">{g.message}</span>}
        </>
      ),
      cellTitle: (g) => g.message ?? undefined,
      sortValue: (g) => g.state,
    },
    GRABBED_COLUMN,
  ]
  return (
    <>
      {historyQ.isError && !historyQ.data ? (
        <ErrorPanel error={historyQ.error} title="Couldn't load the history" onRetry={() => void historyQ.refetch()} />
      ) : items.length === 0 && !historyQ.isPending ? (
        <EmptyState className="acq-empty">No download has finished yet.</EmptyState>
      ) : (
        <>
          {items.length > 0 && (
            <Summary>
              <Part n={sum.total}>{sum.total === 1 ? ' download' : ' downloads'}</Part>
              {sum.imported > 0 && <Part n={sum.imported}> imported</Part>}
              {sum.failed > 0 && <Part n={sum.failed}> failed</Part>}
              {sum.removed > 0 && <Part n={sum.removed}> removed</Part>}
              {sum.lost > 0 && <Part n={sum.lost}> lost</Part>}
            </Summary>
          )}
          <DataTable className="dl-table dt-flat" rows={items} columns={columns} rowKey={(g) => g.id} label="History" prefs={prefs} pageSize={50} loading={historyQ.isPending} initialSort={{ id: 'when', dir: 'desc' }} />
        </>
      )}
      {historyQ.hasNextPage && (
        <button type="button" className="btn acq-more" disabled={historyQ.isFetchingNextPage} onClick={() => void historyQ.fetchNextPage()}>
          {historyQ.isFetchingNextPage ? 'Loading…' : 'Show older downloads'}
        </button>
      )}
    </>
  )
}

type BlockColumn = 'title' | 'reason' | 'when' | 'remove'

/** The releases kownip does not grab again. */
export function BlocklistPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const blockedQ = useBlocklist()
  const unblock = useDeleteBlocked()
  const blockPrefs = useTablePrefs(BLOCKED_TABLE, [])
  const blocked = blockedQ.data?.items ?? []
  const blockColumns: DataTableColumn<(typeof blocked)[number], BlockColumn>[] = [
    { id: 'title', header: 'Release', render: (b) => b.release_title, sortValue: (b) => b.release_title, defaultWidth: 420 },
    { id: 'reason', header: 'Reason', render: (b) => b.reason, sortValue: (b) => b.reason },
    { id: 'when', header: 'Added', render: (b) => when(b.created_at), sortValue: (b) => b.created_at },
    {
      id: 'remove',
      header: 'Remove',
      headerHidden: true,
      render: (b) => (
        <button
          type="button"
          className="btn text"
          aria-label={`Remove ${b.release_title} from the blocklist`}
          onClick={() => unblock.mutate(b.id, { onSuccess: () => toast('The release can be grabbed again.'), onError: (e) => showError(e, "Couldn't remove the entry") })}
        >
          Remove
        </button>
      ),
    },
  ]
  if (blockedQ.isError && !blockedQ.data) {
    return <ErrorPanel error={blockedQ.error} title="Couldn't load the blocklist" onRetry={() => void blockedQ.refetch()} />
  }
  if (blocked.length === 0 && !blockedQ.isPending) return <EmptyState className="acq-empty">No release is blocked.</EmptyState>
  return <DataTable rows={blocked} columns={blockColumns} rowKey={(b) => b.id} label="Blocklist" prefs={blockPrefs} pageSize={25} loading={blockedQ.isPending} />
}
