import { useCallback, useEffect, useRef, useState } from 'react'
import '../AcquisitionDownloads.css'
import { CloseIcon, ConfirmDialog, ErrorPanel, useErrorToast, useToast, EmptyState, InfoIcon, SelectAllIcon, SelectModeIcon, TrashIcon } from '@kow/shared'
import { GrabDetails } from './GrabDetails'
import { useHistory, useBlocklist, useDeleteBlocked, useDeleteBlocklistEntries, type Grab } from '../../api/queries/downloads'
import { useIndexers } from '../../api/queries/indexers'
import { useRowSelection } from '../../hooks/useRowSelection'
import { Tip, Toolbar, ToolDivider, ToolGroup } from '../../components/Toolbar'
import { DataTable, type DataTableColumn } from '../../components/DataTable'
import { useTablePrefs } from '../../components/tablePrefs'
import { PageSizeMenu, rowsPerPage, usePageSize } from '../../components/PageSizeMenu'
import { episodeLabel, episodeSort, historySummary, rowDate, targetTitle, when } from './queueModel'
import { BLOCKED_TABLE, HISTORY_TABLE } from './tables'
import { ACT_COLUMN, EPISODE_COLUMN, EpisodeCell, FORMATS_COLUMN, FormatsCell, Part, QUALITY_COLUMN, QualityCell, ReleaseCell, Summary, TITLE_COLUMN, TitleCell, formatScore, formatsTitle } from './DownloadCells'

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

/** The Date cell: when the release was grabbed (`rowDate`), then the client, faint (on the card layout; the table shows
    them on hover). At its minimum it still holds `Sep 30 2025`. */
export const GRABBED_COLUMN: DataTableColumn<Grab, 'when'> = {
  id: 'when',
  header: 'Date',
  defaultWidth: 120,
  minWidth: 112,
  cellClassName: 'dl-when',
  label: false,
  render: (g) => (
    <>
      <span className="dl-t1 dl-date">{rowDate(g.created_at)}</span>
      <span className="dl-t2">{g.client_name}</span>
    </>
  ),
  cellTitle: (g) => `${when(g.created_at)} · ${g.client_name}`,
  sortValue: (g) => g.created_at,
}

/** The name of an indexer by its id, or null when the grab names none or the indexer was deleted. */
function useIndexerName() {
  const indexers = useIndexers().data?.items
  return (id: string | null) => (id ? indexers?.find((i) => i.id === id)?.name ?? null : null)
}

type HistoryColumn = 'title' | 'release' | 'episode' | 'quality' | 'formats' | 'result' | 'when' | 'act'

/** The finished downloads, newest first, with a summary line over them. A button loads the older ones. */
export function HistoryPanel() {
  const historyQ = useHistory()
  const indexerName = useIndexerName()
  const prefs = useTablePrefs(HISTORY_TABLE, [])
  const items: Grab[] = historyQ.data?.pages.flatMap((p) => p.items) ?? []
  const sum = historySummary(items)
  const [size, setSize] = usePageSize(50)
  const [details, setDetails] = useState<Grab | null>(null)
  const [page, setPage] = useState(0)
  const [pages, setPages] = useState(1)
  // moss sends the history in parts, newest first. On the last page of what is loaded, the next part is asked for, so
  // Next is there while older downloads are left. Unlimited shows what is loaded, with a button for the older ones.
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = historyQ
  const paged = size !== 'all'
  useEffect(() => {
    if (paged && page >= pages - 1 && hasNextPage && !isFetchingNextPage) void fetchNextPage()
  }, [paged, page, pages, hasNextPage, isFetchingNextPage, fetchNextPage])
  const columns: DataTableColumn<Grab, HistoryColumn>[] = [
    { ...TITLE_COLUMN, render: (g) => <TitleCell g={g} />, cellTitle: (g) => g.release_title, sortValue: (g) => targetTitle(g).toLowerCase() },
    // The release as the indexer named it, on one line; the hover text has it whole. A link to its indexer page, if known.
    { id: 'release', header: 'Release', minWidth: 200, cellClassName: 'dl-release', label: false, render: (g) => <ReleaseCell title={g.release_title} url={g.info_url} indexer={indexerName(g.indexer_id)} />, cellTitle: (g) => g.release_title, sortValue: (g) => g.release_title.toLowerCase() },
    { ...EPISODE_COLUMN, render: (g) => <EpisodeCell target={g.target} />, cellTitle: (g) => episodeLabel(g.target)?.sub, sortValue: (g) => episodeSort(g.target) },
    { ...QUALITY_COLUMN, render: (g) => <QualityCell g={g} />, cellTitle: (g) => g.quality_name ?? g.quality ?? undefined, sortValue: (g) => g.quality_name ?? g.quality ?? '' },
    { ...FORMATS_COLUMN, render: (g) => <FormatsCell g={g} />, cellTitle: (g) => formatsTitle(g), sortValue: (g) => formatScore(g) },
    {
      id: 'result',
      header: 'Result',
      defaultWidth: 220,
      minWidth: 140,
      cellClassName: 'dl-result',
      label: false,
      render: (g) => (
        <span className="dl-st">
          <span className={`pill ${RESULT_TONE[g.state] ?? 'neutral'}`}>{RESULT_LABEL[g.state] ?? g.state}</span>
          {g.message && <span className="dl-t3">{g.message}</span>}
        </span>
      ),
      cellTitle: (g) => g.message ?? undefined,
      sortValue: (g) => g.state,
    },
    GRABBED_COLUMN,
    {
      ...ACT_COLUMN,
      defaultWidth: 56,
      render: (g) => (
        <span className="dl-acts">
          <button type="button" className="icon-btn dl-ib" aria-label={`Details of ${g.release_title}`} title="Details" onClick={() => setDetails(g)}>
            <InfoIcon />
          </button>
        </span>
      ),
    },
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
          <DataTable className="dl-table dt-flat" rows={items} columns={columns} rowKey={(g) => g.id} label="History" prefs={prefs} fit loading={historyQ.isPending} initialSort={{ id: 'when', dir: 'desc' }}
            pageSize={rowsPerPage(size)} page={page} onPageChange={setPage} onPagesChange={setPages}
            pagerExtra={<PageSizeMenu noun="Downloads" size={size} onChange={(next) => { setSize(next); setPage(0) }} />}
          />
        </>
      )}
      {details && <GrabDetails grab={details} result={{ label: RESULT_LABEL[details.state] ?? details.state, tone: RESULT_TONE[details.state] ?? 'neutral' }} onClose={() => setDetails(null)} />}
      {!paged && historyQ.hasNextPage && (
        <button type="button" className="btn acq-more" disabled={historyQ.isFetchingNextPage} onClick={() => void historyQ.fetchNextPage()}>
          {historyQ.isFetchingNextPage ? 'Loading…' : 'Show older downloads'}
        </button>
      )}
    </>
  )
}

type BlockColumn = 'title' | 'reason' | 'when' | 'act'

const entryWord = (n: number) => `${n} ${n === 1 ? 'entry' : 'entries'}`

/** The releases kownip does not grab again: one line each, the release as the indexer named it (a link to its indexer
    page, if known), why, and when. A cell cut short shows whole on hover. Select mode works as on Jobs: the toolbar's
    select button or a long press enters it, and the floating group removes the selected entries after a confirm. */
export function BlocklistPanel() {
  const toast = useToast()
  const showError = useErrorToast()
  const blockedQ = useBlocklist()
  const unblock = useDeleteBlocked()
  const unblockMany = useDeleteBlocklistEntries()
  const indexerName = useIndexerName()
  const blockPrefs = useTablePrefs(BLOCKED_TABLE, [])
  const blocked = blockedQ.data?.items ?? []
  const [size, setSize] = usePageSize(25)
  // Every entry, not only the page on screen: a selection stays when the page changes.
  const select = useRowSelection(blocked.map((b) => b.id))
  const selectedCount = select.selection.size
  const [selecting, setSelecting] = useState(false)
  const [removing, setRemoving] = useState<string[]>([])
  const selectButton = useRef<HTMLButtonElement>(null)
  const allSelected = blocked.length > 0 && select.allVisibleSelected
  const longPressRow = (id: string) => {
    setSelecting(true)
    select.selectRow(id, { shift: false, meta: false, ctrl: false })
  }
  const clearRows = select.clear
  const clearSelection = useCallback(() => {
    setSelecting(false)
    clearRows()
  }, [clearRows])

  // Escape leaves select mode, as on Jobs: not while a menu or dialog is open, and not from a text field.
  useEffect(() => {
    if (!selecting) return
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return
      if (document.querySelector('[role="menu"], [role="dialog"], [role="alertdialog"], dialog[open]')) return
      const target = event.target instanceof Element ? event.target : null
      if (target?.closest('input, textarea, select, [contenteditable="true"]')) return
      event.preventDefault()
      clearSelection()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [selecting, clearSelection])

  // Off, the button enters select mode with nothing selected. On, it selects every entry or clears that selection.
  const toggleSelectMode = () => {
    if (!selecting) setSelecting(true)
    else select.toggleAllVisible()
  }
  const selectLabel = !selecting ? 'Select mode' : allSelected ? `Deselect all ${entryWord(blocked.length)}` : `Select all ${entryWord(blocked.length)}`
  const removeLabel = `Remove ${entryWord(selectedCount)} from the blocklist`
  const removingItems = removing.map((id) => blocked.find((b) => b.id === id)?.release_title ?? id)
  const confirmRemove = () => {
    unblockMany.mutate(removing, {
      onSuccess: ({ deleted }) => {
        setRemoving([])
        clearSelection()
        toast(deleted.length === 1 ? 'The release can be grabbed again.' : `${deleted.length} releases can be grabbed again.`)
      },
      onError: (e) => showError(e, "Couldn't remove the entries"),
    })
  }

  const blockColumns: DataTableColumn<(typeof blocked)[number], BlockColumn>[] = [
    {
      id: 'title',
      header: 'Release',
      hideable: false,
      minWidth: 280,
      cellClassName: 'dl-title',
      label: false,
      render: (b) => <ReleaseCell title={b.release_title} url={b.info_url} indexer={indexerName(b.indexer_id)} />,
      cellTitle: (b) => b.release_title,
      sortValue: (b) => b.release_title.toLowerCase(),
    },
    {
      id: 'reason',
      header: 'Reason',
      defaultWidth: 360,
      cellClassName: 'dl-reason',
      label: false,
      render: (b) => <span className="dl-t3">{b.reason}</span>,
      cellTitle: (b) => b.reason,
      sortValue: (b) => b.reason,
    },
    {
      id: 'when',
      header: 'Added',
      defaultWidth: 120,
      minWidth: 112,
      cellClassName: 'dl-when',
      label: false,
      render: (b) => <span className="dl-t1 dl-date">{rowDate(b.created_at)}</span>,
      cellTitle: (b) => when(b.created_at),
      sortValue: (b) => b.created_at,
    },
    {
      ...ACT_COLUMN,
      defaultWidth: 64,
      render: (b) => (
        <span className="dl-acts">
          <button
            type="button"
            className="icon-btn dl-ib"
            aria-label={`Remove ${b.release_title} from the blocklist`}
            title="Remove from the blocklist"
            onClick={() => unblock.mutate(b.id, { onSuccess: () => toast('The release can be grabbed again.'), onError: (e) => showError(e, "Couldn't remove the entry") })}
          >
            <TrashIcon />
          </button>
        </span>
      ),
    },
  ]
  if (blockedQ.isError && !blockedQ.data) {
    return <ErrorPanel error={blockedQ.error} title="Couldn't load the blocklist" onRetry={() => void blockedQ.refetch()} />
  }
  if (blocked.length === 0 && !blockedQ.isPending) return <EmptyState className="acq-empty">No release is blocked.</EmptyState>
  return (
    <>
      <Toolbar
        label="Blocklist actions"
        lead={blocked.length > 0 && <Summary><Part n={blocked.length}>{blocked.length === 1 ? ' release blocked' : ' releases blocked'}</Part></Summary>}
      >
        {selecting && (
          <>
            <ToolGroup bulk float>
              <span className="sel-count">{selectedCount} selected</span>
              <button type="button" className="icon-btn" aria-label={removeLabel} disabled={selectedCount === 0} onClick={() => setRemoving(select.selectedIds())}>
                <TrashIcon />
                <Tip>{removeLabel}</Tip>
              </button>
              <button type="button" className="icon-btn bulk-clear" aria-label={selectedCount > 0 ? 'Clear selection' : 'Leave select mode'} onClick={clearSelection}>
                <CloseIcon />
                <Tip>{selectedCount > 0 ? 'Clear selection' : 'Leave select mode'}</Tip>
              </button>
            </ToolGroup>
            <ToolDivider />
          </>
        )}
        <ToolGroup bulk>
          <button
            ref={selectButton}
            type="button"
            className="icon-btn bulk-select"
            aria-label={selectLabel}
            aria-pressed={selecting ? allSelected : false}
            disabled={blocked.length === 0}
            onClick={toggleSelectMode}
          >
            {selecting ? <SelectAllIcon /> : <SelectModeIcon />}
            <Tip end>{selectLabel}</Tip>
          </button>
          <span className="sr" aria-live="polite">{selectedCount > 0 ? `${entryWord(selectedCount)} selected` : 'Selection cleared'}</span>
        </ToolGroup>
      </Toolbar>
      <DataTable className="dl-table dt-flat" rows={blocked} columns={blockColumns} rowKey={(b) => b.id} label="Blocklist" prefs={blockPrefs}
        selectedIds={select.selection} onRowSelect={select.selectRow} onRowLongPress={longPressRow} selecting={selecting} plainClickOpens onOrderChange={select.rememberOrder}
        pageSize={rowsPerPage(size)} pagerExtra={<PageSizeMenu noun="Entries" size={size} onChange={setSize} />} loading={blockedQ.isPending} initialSort={{ id: 'when', dir: 'desc' }} />
      {removing.length > 0 && (
        <ConfirmDialog
          layer="page"
          tone="danger"
          title={`Remove ${entryWord(removing.length)} from the blocklist?`}
          confirmLabel="Remove"
          pendingLabel="Removing…"
          pending={unblockMany.isPending}
          onConfirm={confirmRemove}
          onCancel={() => setRemoving([])}
          returnFocus={selectButton}
        >
          <ul className="confirm-names">
            {removingItems.map((name, i) => <li key={removing[i]}>{name}</li>)}
          </ul>
          <p>{removing.length === 1 ? 'kownip can grab this release again.' : 'kownip can grab these releases again.'}</p>
        </ConfirmDialog>
      )}
    </>
  )
}
