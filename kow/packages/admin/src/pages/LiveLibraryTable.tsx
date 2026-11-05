/* The live libraries table: one flat table for every library, movie or show. It copies the
   approved mock's table, but every figure comes from moss: the dashboard counts joined by
   library id, the latest scan and the live job list. The columns, the settings menu labels and
   the sort keys are one list, so the table and its menu cannot drift apart. */
import type { ReactNode } from 'react'
import type { Job, LibraryCounts } from '../api/client'
import { DataTable, type DataTableColumn } from '../components/DataTable'
import { DotsIcon, Menu, type MenuEntry } from '@kow/shared'
import { ProgressBar } from '../components/ProgressBar'
import type { TablePrefsController } from '../components/tablePrefs'
import { Dash, StatusPill, statusLabel } from './LibraryStatus'
import {
  DEFAULT_SORT,
  KIND_LABEL,
  formatBytes,
  librarySortValue,
  type LibraryRow,
  type SortKey,
  when,
} from './librariesModel'

const num = (n: number) => n.toLocaleString('en-GB')
const figure = (n: number | undefined) => (n === undefined ? '—' : num(n))
const size = (c: LibraryCounts | undefined) => (c?.size_bytes === undefined ? '— size' : formatBytes(c.size_bytes))

const SEASONS_NOTE = 'moss counts seasons only for show libraries'
const EPISODES_NOTE = 'moss counts episodes only for show libraries'
const ITEMS_NOTE = 'Movies for a movie library, series for a show library'
const COUNTS_NOTE = 'Counts are unavailable right now.'

const PHASE: Record<string, string> = {
  walking: 'Walking files',
  indexing: 'Indexing',
  probing: 'Probing files',
  cleaning: 'Cleaning up',
}

/** The running job's own progress: a scan phase, a metadata match, or nothing yet. */
export function Progress({ job, library }: { job: Job | undefined; library: string }) {
  if (!job) return <Dash />
  const p = job.progress
  if (!p) return <Dash />
  if ('phase' in p) {
    if (p.phase === 'walking') {
      return <span className="live-walk">Walking files · {num(p.found)} found</span>
    }
    if (p.phase === 'probing') {
      return (
        <ProgressBar
          key={job.id}
          done={p.probed}
          total={p.to_probe}
          label={`${library} scan progress`}
        />
      )
    }
    return <span className="live-walk">{PHASE[p.phase] ?? 'Working'} · {num(p.found)} files found</span>
  }
  if (p.total > 0) {
    return (
      <ProgressBar
        key={job.id}
        done={p.done}
        total={p.total}
        label={`${library} metadata progress`}
      />
    )
  }
  return <span className="live-walk">Matching metadata</span>
}

function CountCell({ value }: { value: number | undefined }) {
  return value === undefined ? <Dash title={COUNTS_NOTE} /> : <>{num(value)}</>
}

export type LiveColumnId = SortKey | 'act'

type LibraryColumn = DataTableColumn<LibraryRow, LiveColumnId>

/** Everything a column is except how it paints a row. The settings menu reads this list too. */
type LibraryColumnInfo = Omit<LibraryColumn, 'render' | 'sortValue'>

/** The table's columns in order. Library and Actions cannot be hidden; the counts that most libraries do not need
    start hidden and come back from the table settings menu. */
export const LIBRARY_COLUMNS: readonly LibraryColumnInfo[] = [
  // Library has no default width: it takes whatever the fixed columns leave (at least 140) until
  // someone resizes it, after which it is an ordinary set width.
  { id: 'name', header: 'Library', hideable: false, label: false, cellClassName: 'name', minWidth: 140 },
  { id: 'kind', header: 'Kind', defaultWidth: 76, cellClassName: 'kind' },
  { id: 'items', header: 'Items', headerTitle: ITEMS_NOTE, numeric: true, defaultWidth: 70 },
  { id: 'seasons', header: 'Seasons', defaultHidden: true, numeric: true, defaultWidth: 74, cellClassName: 'dim' },
  { id: 'episodes', header: 'Episodes', defaultHidden: true, headerTitle: EPISODES_NOTE, numeric: true, defaultWidth: 82 },
  { id: 'size', header: 'Size', numeric: true, defaultWidth: 74, cellClassName: 'dim' },
  { id: 'unmatched', header: 'Unmatched', defaultHidden: true, numeric: true, defaultWidth: 88, cellClassName: 'dim' },
  { id: 'unprobed', header: 'Not probed', defaultHidden: true, numeric: true, defaultWidth: 88, cellClassName: 'dim' },
  {
    id: 'added',
    header: 'Date added',
    defaultWidth: 124,
    cellClassName: 'last dim',
    cellTitle: (row) => row.lib.created_at,
  },
  {
    id: 'last',
    header: 'Last scan',
    defaultWidth: 158,
    cellClassName: 'last dim',
    cellTitle: (row) => row.lib.last_scan_at,
  },
  { id: 'progress', header: 'Progress', defaultWidth: 150, cellClassName: 'live-progress' },
  { id: 'state', header: 'State', defaultWidth: 188, cellClassName: 'state', cellTitle: (row) => statusLabel(row.kind, row.running) },
  {
    id: 'act',
    header: 'Actions',
    defaultWidth: 44,
    hideable: false,
    resizable: false,
    headerHidden: true,
    label: false,
    cellClassName: 'act',
    pinned: 'right',
  },
]

export interface LibraryTableActions {
  /** Open the library's page. */
  onOpen: (id: string) => void
  /** Open the read-only info drawer. */
  onInfo: (id: string) => void
  onEdit: (id: string) => void
  onRemove: (id: string) => void
  onScan: (id: string) => void
  onRefreshMetadata: (id: string) => void
  onCancel: (jobId: string) => void
}

/** What a row's menu offers when its row is one of several selected: the actions that apply to all. */
export interface LibraryBulkActions {
  onScan: () => void
  onRefreshMetadata: () => void
  onRemove: () => void
}

interface ColumnContext {
  counts: Map<string, LibraryCounts>
  now: Date
  actions: LibraryTableActions
  selectedIds: ReadonlySet<string>
  bulk: LibraryBulkActions
}

const by = (counts: Map<string, LibraryCounts>, key: SortKey) => (row: LibraryRow) =>
  librarySortValue(row, counts, key)

/** How a row paints each column; the data it needs is captured once per table instance. */
const CELLS: Record<LiveColumnId, (ctx: ColumnContext) => Pick<LibraryColumn, 'render' | 'sortValue'>> = {
  name: ({ counts, now }) => ({
    sortValue: by(counts, 'name'),
    render: (row) => {
      const { lib } = row
      const c = counts.get(lib.id)
      const kindLabel = KIND_LABEL[lib.kind]
      const summary =
        lib.kind === 'movies'
          ? `${kindLabel} · ${figure(c?.movies)} items · ${size(c)} · ${figure(c?.unmatched)} unmatched · ${figure(c?.unprobed)} not probed`
          : `${kindLabel} · ${figure(c?.series)} series · ${figure(c?.seasons)} seasons · ${figure(c?.episodes)} episodes · ${figure(c?.unmatched)} unmatched`
      return (
        <>
          <span className="nm">{lib.name}</span>
          <span className="p mono" title={lib.root_path}>{lib.root_path}</span>
          <span className="meta2">
            <span className="meta2-sum">{summary}</span>
            <span className="meta2-scan">
              {lib.last_scan_at ? `Last scan ${when(lib.last_scan_at, now)}` : 'Never scanned'}
            </span>
          </span>
        </>
      )
    },
  }),
  kind: ({ counts }) => ({
    sortValue: by(counts, 'kind'),
    render: (row) => KIND_LABEL[row.lib.kind],
  }),
  items: ({ counts }) => ({
    sortValue: by(counts, 'items'),
    render: (row) => (
      <CountCell value={row.lib.kind === 'movies' ? counts.get(row.lib.id)?.movies : counts.get(row.lib.id)?.series} />
    ),
  }),
  seasons: ({ counts }) => ({
    sortValue: by(counts, 'seasons'),
    render: (row) => (
      row.lib.kind === 'shows'
        ? <CountCell value={counts.get(row.lib.id)?.seasons} />
        : <Dash title={SEASONS_NOTE} />
    ),
  }),
  episodes: ({ counts }) => ({
    sortValue: by(counts, 'episodes'),
    render: (row) => (
      row.lib.kind === 'shows'
        ? <CountCell value={counts.get(row.lib.id)?.episodes} />
        : <Dash title={EPISODES_NOTE} />
    ),
  }),
  size: ({ counts }) => ({
    sortValue: by(counts, 'size'),
    render: (row) => {
      const bytes = counts.get(row.lib.id)?.size_bytes
      return bytes === undefined ? <Dash title={COUNTS_NOTE} /> : <>{formatBytes(bytes)}</>
    },
  }),
  unmatched: ({ counts }) => ({
    sortValue: by(counts, 'unmatched'),
    render: (row) => <CountCell value={counts.get(row.lib.id)?.unmatched} />,
  }),
  unprobed: ({ counts }) => ({
    sortValue: by(counts, 'unprobed'),
    render: (row) => <CountCell value={counts.get(row.lib.id)?.unprobed} />,
  }),
  added: ({ counts }) => ({
    sortValue: by(counts, 'added'),
    render: (row) => {
      const d = new Date(row.lib.created_at)
      return Number.isNaN(d.getTime()) ? <Dash /> : d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' })
    },
  }),
  last: ({ counts, now }) => ({
    sortValue: by(counts, 'last'),
    render: (row) => (row.lib.last_scan_at ? when(row.lib.last_scan_at, now) : <Dash />),
  }),
  progress: ({ counts }) => ({
    sortValue: by(counts, 'progress'),
    render: (row) => <Progress job={row.running} library={row.lib.name} />,
  }),
  state: ({ counts }) => ({
    sortValue: by(counts, 'state'),
    render: (row) => <StatusPill kind={row.kind} job={row.running} />,
  }),
  act: ({ actions, selectedIds, bulk }) => ({
    render: (row) => {
      const { lib, running } = row
      const many = selectedIds.size > 1 && selectedIds.has(lib.id)
      const items: MenuEntry[] = many ? [
        { group: `${selectedIds.size} libraries selected` },
        { label: 'Scan selected', onSelect: bulk.onScan },
        { label: 'Refresh metadata of selected', onSelect: bulk.onRefreshMetadata },
        'separator',
        { label: 'Remove selected', onSelect: bulk.onRemove },
      ] : [
        { label: 'Open library', onSelect: () => actions.onOpen(lib.id) },
        { label: 'Scan library', onSelect: () => actions.onScan(lib.id) },
        { label: 'Refresh metadata', onSelect: () => actions.onRefreshMetadata(lib.id) },
        ...(running ? [{ label: 'Cancel job', onSelect: () => actions.onCancel(running.id) }] : []),
        'separator',
        { label: 'Get info…', onSelect: () => actions.onInfo(lib.id) },
        { label: 'Edit library', onSelect: () => actions.onEdit(lib.id) },
        { label: 'Remove library', onSelect: () => actions.onRemove(lib.id) },
      ]
      return (
        <Menu
          label={many ? `Actions for ${selectedIds.size} selected libraries` : `Actions for ${lib.name}`}
          triggerClassName="icon-btn row-menu"
          triggerLabel={`Actions for ${lib.name}`}
          items={items}
        >
          <DotsIcon />
        </Menu>
      )
    },
  }),
}

export function libraryColumns(context: ColumnContext): LibraryColumn[] {
  return LIBRARY_COLUMNS.map((info) => ({ ...info, ...CELLS[info.id](context) }))
}

interface LiveLibraryTableProps {
  rows: LibraryRow[]
  counts: Map<string, LibraryCounts>
  now: Date
  selectedIds: ReadonlySet<string>
  prefs: TablePrefsController
  loading?: boolean
  onRowSelect: (id: string, modifiers: { shift: boolean; meta: boolean; ctrl: boolean }) => void
  onRowLongPress: (id: string) => void
  /** Select mode is on, even with nothing selected: a tap toggles a row instead of opening it. */
  selecting: boolean
  onOrderChange: (ids: string[]) => void
  /** Libraries per page; omit to show them all. */
  pageSize?: number
  pagerExtra?: ReactNode
  page?: number
  onPageChange?: (page: number) => void
  onPagesChange?: (pages: number) => void
  onOpen: (id: string) => void
  onInfo: (id: string) => void
  onEdit: (id: string) => void
  onRemove: (id: string) => void
  onScan: (id: string) => void
  onRefreshMetadata: (id: string) => void
  onCancel: (jobId: string) => void
  bulk: LibraryBulkActions
}

export function LiveLibraryTable({
  rows,
  counts,
  now,
  selectedIds,
  prefs,
  loading = false,
  onRowSelect,
  onRowLongPress,
  selecting,
  onOrderChange,
  pageSize,
  pagerExtra,
  page,
  onPageChange,
  onPagesChange,
  onOpen,
  onInfo,
  onEdit,
  onRemove,
  onScan,
  onRefreshMetadata,
  onCancel,
  bulk,
}: LiveLibraryTableProps) {
  const columns = libraryColumns({ counts, now, selectedIds, bulk, actions: { onOpen, onInfo, onEdit, onRemove, onScan, onRefreshMetadata, onCancel } })
  return (
    <DataTable
      className="live-table dt-flat"
      label="Libraries"
      rows={rows}
      columns={columns}
      rowKey={(row) => row.lib.id}
      initialSort={{ id: DEFAULT_SORT.key, dir: DEFAULT_SORT.dir }}
      prefs={prefs}
      selectedIds={selectedIds}
      onRowSelect={onRowSelect}
      onOrderChange={onOrderChange}
      pageSize={pageSize}
      pagerExtra={pagerExtra}
      page={page}
      onPageChange={onPageChange}
      onPagesChange={onPagesChange}
      onRowOpen={onOpen}
      onRowDoubleClick={onEdit}
      onRowLongPress={onRowLongPress}
      selecting={selecting}
      plainClickOpens
      loading={loading}
    />
  )
}
