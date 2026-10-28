import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import type { Library } from '../api/client'
import {
  mutationMessage,
  useCancelJob,
  useDashboard,
  useDeleteLibraries,
  useJobs,
  useLatestScans,
  useLibraries,
  useRefreshLibrariesMetadata,
  useRefreshLibraryMetadata,
  useScanAllLibraries,
  useScanLibraries,
  useScanLibrary,
  type BulkFailure,
} from '../api/hooks'
import { ConfirmDialog } from '../components/Drawer'
import {
  AddIcon,
  CloseIcon,
  DotsIcon,
  FilterIcon,
  GearIcon,
  RefreshIcon,
  ScanIcon,
  SelectAllIcon,
  TrashIcon,
} from '../components/icons'
import { Menu, type MenuEntry } from '../components/Menu'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { mockMessage, useToast } from '../hooks/useToast'
import { CreateLibraryDrawer } from './CreateLibraryDrawer'
import { LiveLibraryDrawer } from './LiveLibraryDrawer'
import { LIBRARY_COLUMNS, LiveLibraryTable } from './LiveLibraryTable'
import { ActivityPanel, ErrorIcon, JobsPanel } from './LibraryPanels'
import {
  hms,
  lastFinishedScan,
  runningJob,
  statusOf,
  type LibraryRow,
  type StatusKind,
} from './librariesModel'
import './pages.css'
import './Libraries.css'

const SHORTCUTS = 'Press / to search. Press Escape to close a menu or leave the search field.'
const NOTE = 'Size and Seasons are not reported by moss yet.'

/** One prefs key per table; the page owns the instance so the gear menu and the table agree. */
const TABLE_STORE = localStorageTablePrefs('kow.libraries.table')
const DEFAULT_HIDDEN = LIBRARY_COLUMNS.filter((column) => column.defaultHidden).map((column) => column.id)

/** One active filter at a time. Kind and state are separate choices for now; saved filters come later. */
type FilterId = 'all' | Library['kind'] | StatusKind
const FILTER_LABEL: Record<FilterId, string> = {
  all: 'All libraries',
  movies: 'Movies',
  shows: 'Shows',
  running: 'Running',
  failed: 'Failed files',
  new: 'Not scanned',
  ok: 'Scanned',
}
const FILTER_GROUPS: FilterId[][] = [
  ['all'],
  ['movies', 'shows'],
  ['running', 'failed', 'new', 'ok'],
]

const libraryCount = (n: number) => `${n} ${n === 1 ? 'library' : 'libraries'}`

/** The rail's quiet tooltip, placed below the icon: visible on hover and keyboard focus only. */
function Tip({ children, end = false }: { children: ReactNode; end?: boolean }) {
  return (
    <span className={`tip${end ? ' tip-end' : ''}`} aria-hidden="true">
      {children}
    </span>
  )
}

function useNow(everyMs = 30000) {
  const [now, setNow] = useState(() => new Date())
  useEffect(() => {
    const t = setInterval(() => setNow(new Date()), everyMs)
    return () => clearInterval(t)
  }, [everyMs])
  return now
}

export function Libraries() {
  const toast = useToast()
  const { query } = useGlobalSearch()
  const now = useNow()
  const libsQ = useLibraries()
  const jobsQ = useJobs()
  const dashQ = useDashboard()
  const libs = useMemo(() => libsQ.data?.items ?? [], [libsQ.data])
  const jobs = useMemo(() => jobsQ.data?.items ?? [], [jobsQ.data])
  const scansQ = useLatestScans(libs.map((l) => l.id))
  const scan = useScanLibrary()
  const scanAll = useScanAllLibraries()
  const scanSelected = useScanLibraries()
  const refreshMetadata = useRefreshLibraryMetadata()
  const refreshSelected = useRefreshLibrariesMetadata()
  const removeSelected = useDeleteLibraries()
  const cancel = useCancelJob()
  const tablePrefs = useTablePrefs(TABLE_STORE, DEFAULT_HIDDEN)
  const [filter, setFilter] = useState<FilterId>('all')
  const [selection, setSelection] = useState<ReadonlySet<string>>(() => new Set())
  const [picked, setPicked] = useState<string | undefined>()
  const [open, setOpen] = useState<{ id: string; section?: 'edit' | 'remove' } | null>(null)
  const [adding, setAdding] = useState(false)
  const [removeTargets, setRemoveTargets] = useState<string[]>([])
  const [removeFailures, setRemoveFailures] = useState<BulkFailure[]>([])
  /** The row a shift range starts from, and the displayed order the table last reported. */
  const anchor = useRef<string | undefined>(undefined)
  const order = useRef<string[]>([])
  const rememberOrder = useCallback((ids: string[]) => { order.current = ids }, [])
  /** Where focus lands after a bulk remove, whose opener unmounts with the selection. */
  const selectAll = useRef<HTMLButtonElement>(null)

  const rows: LibraryRow[] = libs.map((lib, i) => {
    const last = lastFinishedScan(lib.id, scansQ[i]?.data, jobs)
    return { lib, kind: statusOf(lib, jobs, last), running: runningJob(lib.id, jobs), scan: last }
  })
  const counts = useMemo(
    () => new Map((dashQ.data?.library_counts ?? []).map((c) => [c.library_id, c])),
    [dashQ.data],
  )
  const q = query.trim().toLowerCase()
  const matchesSearch = (r: LibraryRow) =>
    !q || `${r.lib.name} ${r.lib.root_path}`.toLowerCase().includes(q)
  const searched = rows.filter(matchesSearch)
  const matchesFilter = (r: LibraryRow) =>
    filter === 'all' ||
    (filter === 'movies' || filter === 'shows' ? r.lib.kind === filter : r.kind === filter)
  const shown = searched.filter(matchesFilter)
  const selected = shown.find((r) => r.lib.id === picked) ?? shown.find((r) => r.kind === 'failed') ?? shown[0]
  const openRow = open ? rows.find((r) => r.lib.id === open.id) : undefined

  // Selection is only ever a visible set. Search and filter prune it; sorting does not, because the
  // ids stay the same and only their order changes. Adjusting it during render (the documented
  // "state derived from the view" pattern) commits the prune before the new rows paint.
  const visibleKey = shown.map((r) => r.lib.id).join('\u0001')
  const [view, setView] = useState(visibleKey)
  if (view !== visibleKey) {
    const visible = new Set(visibleKey ? visibleKey.split('\u0001') : [])
    setView(visibleKey)
    setSelection((previous) => {
      if ([...previous].every((id) => visible.has(id))) return previous
      return new Set([...previous].filter((id) => visible.has(id)))
    })
  }

  const selectedCount = selection.size
  const allVisibleSelected = shown.length > 0 && shown.every((r) => selection.has(r.lib.id))
  const librariesWord = libraryCount(shown.length)
  const selectAllLabel = shown.length === 0
    ? 'Select all libraries'
    : allVisibleSelected
      ? `Deselect all ${librariesWord}`
      : `Select all ${librariesWord}`

  const selectRow = (id: string, modifiers: { shift: boolean; meta: boolean; ctrl: boolean }) => {
    setPicked(id)
    const from = modifiers.shift ? anchor.current : undefined
    const start = from === undefined ? -1 : order.current.indexOf(from)
    const end = order.current.indexOf(id)
    const ranged = from !== undefined && start >= 0 && end >= 0
    setSelection((previous) => {
      const next = new Set(previous)
      if (ranged) {
        // A shift range follows the rows as they are shown and adds every row between the anchor
        // and the clicked row, including the anchor itself: Shift-clicking the anchor must never
        // remove it. A plain click is the toggle.
        const [first, last] = start < end ? [start, end] : [end, start]
        for (let index = first; index <= last; index += 1) {
          const rowId = order.current[index]
          if (rowId !== undefined) next.add(rowId)
        }
        return next
      }
      if (next.has(id)) next.delete(id)
      else next.add(id)
      return next
    })
    // Every other click starts a range where it landed, a shift-click with no anchor included:
    // that one acts as a plain toggle, so a second shift-click extends from it.
    if (!ranged) anchor.current = id
  }

  const toggleAllVisible = () => {
    setSelection((previous) => {
      const next = new Set(previous)
      if (allVisibleSelected) for (const row of shown) next.delete(row.lib.id)
      else for (const row of shown) next.add(row.lib.id)
      return next
    })
  }

  const clearSelection = () => {
    anchor.current = undefined
    setSelection(new Set<string>())
  }

  const selectedIds = () => {
    // Follow the order on screen (the table sorts), and fall back to the API order for any row the
    // table has not reported yet.
    const ordered = order.current.filter((id) => selection.has(id))
    const seen = new Set(ordered)
    return [...ordered, ...shown.filter((r) => selection.has(r.lib.id) && !seen.has(r.lib.id)).map((r) => r.lib.id)]
  }

  // One bulk batch at a time. The buttons disable while either runs, and the ref stops a click or
  // key press that arrives before that disabled state has painted from starting a second batch.
  const bulkPending = scanSelected.isPending || refreshSelected.isPending
  const bulkStarted = useRef(false)
  const startBulk = (run: (ids: string[], done: () => void) => void) => {
    if (bulkStarted.current || bulkPending) return
    const ids = selectedIds()
    if (ids.length === 0) return
    bulkStarted.current = true
    run(ids, () => { bulkStarted.current = false })
  }
  const scanSelection = () =>
    startBulk((ids, done) => scanSelected.mutate(ids, { onSettled: done }))
  const refreshSelection = () =>
    startBulk((ids, done) => refreshSelected.mutate(ids, { onSettled: done }))

  const openRemove = () => {
    setRemoveFailures([])
    setRemoveTargets(selectedIds())
  }

  const closeRemove = () => {
    setRemoveFailures([])
    setRemoveTargets([])
  }

  const confirmRemove = () => {
    removeSelected.mutate(removeTargets, {
      onSuccess: (outcome) => {
        if (outcome.failed.length === 0) {
          closeRemove()
          clearSelection()
          return
        }
        // Keep the dialog open on the libraries that failed, and keep only those selected.
        const failedIds = outcome.failed.map((failure) => failure.id)
        setRemoveFailures(outcome.failed)
        setRemoveTargets(failedIds)
        setSelection(new Set(failedIds))
        anchor.current = undefined
      },
    })
  }

  const loading = libsQ.isPending
  const failed = libsQ.isError && !libsQ.data
  const stale = libsQ.isError && !!libsQ.data
  const mock = (action: string) => ({ label: action, onSelect: () => toast(mockMessage(action)) })
  const retry = () => { void libsQ.refetch(); void jobsQ.refetch() }
  const lastGood = libsQ.dataUpdatedAt ? new Date(libsQ.dataUpdatedAt) : undefined
  const count = (id: FilterId) =>
    id === 'all'
      ? searched.length
      : id === 'movies' || id === 'shows'
        ? searched.filter((r) => r.lib.kind === id).length
        : searched.filter((r) => r.kind === id).length
  const filterItems: MenuEntry[] = []
  FILTER_GROUPS.forEach((group, index) => {
    if (index > 0) filterItems.push('separator')
    for (const id of group) {
      filterItems.push({
        label: `${FILTER_LABEL[id]} (${count(id)})`,
        onSelect: () => setFilter(id),
        checked: filter === id,
      })
    }
  })
  const resultCount =
    filter === 'all'
      ? libraryCount(shown.length)
      : `${shown.length} of ${searched.length} ${searched.length === 1 ? 'library' : 'libraries'}`
  const columnChoices = LIBRARY_COLUMNS.filter((column) => column.hideable !== false)
  const hiddenColumns = columnChoices.filter((column) => tablePrefs.isHidden(column.id)).length
  const columnItems: MenuEntry[] = [
    { group: 'Columns' },
    ...columnChoices.map((column) => ({
      label: column.header,
      checked: !tablePrefs.isHidden(column.id),
      onSelect: () => tablePrefs.toggle(column.id),
    })),
    'separator',
    { label: 'Show all columns', onSelect: tablePrefs.showAll },
  ]
  const settingsLabel = hiddenColumns === 0
    ? 'Table settings'
    : `Table settings: ${hiddenColumns} of ${columnChoices.length} columns hidden`
  const filterLabel = filter === 'all' ? 'Filter libraries' : `Filter: ${FILTER_LABEL[filter]}`

  const pick = (id: string, section?: 'edit' | 'remove') => {
    setPicked(id)
    setOpen({ id, section })
  }

  const selectedWord = `${selectedCount} ${selectedCount === 1 ? 'selected library' : 'selected libraries'}`
  const bulkAction = (label: string) => `${label} ${selectedWord}`

  const removeItems = removeTargets.map((id) => ({
    id,
    name: libs.find((lib) => lib.id === id)?.name ?? id,
  }))
  const removeCount = removeTargets.length
  const removeWord = libraryCount(removeCount)

  const table = (items: LibraryRow[], skeleton = false) => (
    <LiveLibraryTable
      rows={items}
      counts={counts}
      now={now}
      selectedIds={selection}
      prefs={tablePrefs}
      loading={skeleton}
      onRowSelect={selectRow}
      onOrderChange={rememberOrder}
      onOpen={(id) => pick(id)}
      onEdit={(id) => pick(id, 'edit')}
      onRemove={(id) => pick(id, 'remove')}
      onScan={(id) => scan.mutate(id)}
      onRefreshMetadata={(id) => refreshMetadata.mutate(id)}
      onCancel={(jobId) => cancel.mutate(jobId)}
      // These only run from the row menu's click handlers; the ref they touch is never read in render.
      // eslint-disable-next-line react-hooks/refs
      bulk={{ onScan: scanSelection, onRefreshMetadata: refreshSelection, onRemove: openRemove }}
    />
  )

  return (
    <div className="libs">
      <div className="title-row">
        <h1>Libraries</h1>
      </div>

      {stale && (
        <div className="banner" role="alert">
          <ErrorIcon />
          <span>
            Can't reach moss.{lastGood ? ` Last success ${hms(lastGood)}.` : ''} Showing that data, which is now stale.
          </span>
          <button className="btn" type="button" onClick={retry}>Retry</button>
        </div>
      )}

      <div className="toolbar" role="toolbar" aria-label="Library actions">
        <div className="toolbar-lead">
          <span className="count">{loading || failed ? '' : resultCount}</span>
          <span className="moss-note">{NOTE}</span>
        </div>
        {/* The actions sit together at the right end: selection, add, what acts on the selection, then
            the view tools and the page actions. A divider stands between two groups that both have
            something in them, so an empty selection never leaves one on its own. */}
        <div className="toolbar-tools">
          {selectedCount > 0 && (
            <>
              <div className="tool-group bulk">
                <span className="sel-count">{selectedCount} selected</span>
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={bulkAction('Scan')}
                  disabled={bulkPending}
                  onClick={scanSelection}
                >
                  <ScanIcon />
                  <Tip>{bulkAction('Scan')}</Tip>
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={`Refresh metadata for ${selectedWord}`}
                  disabled={bulkPending}
                  onClick={refreshSelection}
                >
                  <RefreshIcon />
                  <Tip>{`Refresh metadata for ${selectedWord}`}</Tip>
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  aria-label={bulkAction('Remove')}
                  onClick={openRemove}
                >
                  <TrashIcon />
                  <Tip>{bulkAction('Remove')}</Tip>
                </button>
                <button
                  type="button"
                  className="icon-btn bulk-clear"
                  aria-label="Clear selection"
                  onClick={clearSelection}
                >
                  <CloseIcon />
                  <Tip>Clear selection</Tip>
                </button>
              </div>
              <span className="tool-divider" aria-hidden="true" />
            </>
          )}
          <div className="tool-group bulk">
            <button
              ref={selectAll}
              type="button"
              className="icon-btn bulk-select"
              aria-label={selectAllLabel}
              aria-pressed={allVisibleSelected}
              disabled={shown.length === 0}
              onClick={toggleAllVisible}
            >
              <SelectAllIcon />
              <Tip>{selectAllLabel}</Tip>
            </button>
            <span className="sr" aria-live="polite">
              {selectedCount > 0 ? `${libraryCount(selectedCount)} selected` : 'Selection cleared'}
            </span>
          </div>
          <span className="tool-divider" aria-hidden="true" />
          <div className="tool-group">
            <button
              type="button"
              className="icon-btn add-btn"
              aria-label="Add library"
              onClick={() => setAdding(true)}
            >
              <AddIcon />
              <Tip>Add library</Tip>
            </button>
          </div>
          <span className="tool-divider" aria-hidden="true" />
          <div className="tool-group">
            <Menu
              label="Filter libraries"
              triggerClassName={`icon-btn filter-btn${filter === 'all' ? '' : ' on'}`}
              triggerLabel={filterLabel}
              triggerTip={filterLabel}
              selection="single"
              items={filterItems}
            >
              <FilterIcon />
            </Menu>
            <Menu
              label="Table settings"
              triggerClassName={`icon-btn table-settings-btn${hiddenColumns === 0 ? '' : ' on'}`}
              triggerLabel={settingsLabel}
              triggerTip={settingsLabel}
              triggerTipEnd
              selection="multiple"
              items={columnItems}
              closeOnSelect={false}
            >
              <GearIcon />
            </Menu>
            <Menu
              label="Actions"
              triggerClassName="icon-btn page-actions-btn"
              triggerLabel="Actions"
              triggerTip="Actions"
              triggerTipEnd
              phoneAlign="start"
              items={[
                { label: 'Scan all libraries', onSelect: () => scanAll.mutate(libs.map((l) => l.id)) },
                mock('Refresh metadata'),
                mock('Clear cache'),
                'separator',
                { label: 'Keyboard shortcuts', onSelect: () => toast(SHORTCUTS) },
              ]}
            >
              <DotsIcon />
            </Menu>
          </div>
        </div>
      </div>

      {loading ? (
        table([], true)
      ) : failed ? (
        <section aria-label="Libraries">
          <div className="err" role="alert">
            <ErrorIcon />
            <span>Couldn't load libraries. Is moss running?</span>
            <button className="btn text" type="button" onClick={retry}>Retry</button>
          </div>
        </section>
      ) : rows.length === 0 ? (
        <section aria-label="Libraries">
          <div className="empty">
            <span>No libraries yet. Add one to start scanning your media.</span>
            <button className="btn" type="button" onClick={() => setAdding(true)}>
              Add your first library
            </button>
          </div>
        </section>
      ) : shown.length === 0 ? (
        <p className="live-none" role="status">No library matches this view.</p>
      ) : (
        table(shown)
      )}

      <div className={`lower${loading || failed || rows.length === 0 ? ' ragged' : ''}`}>
        <ActivityPanel
          library={failed || rows.length === 0 ? undefined : selected?.lib}
          jobs={jobsQ.data ? jobs : undefined}
          scan={selected?.scan}
          loading={loading}
          jobsLoading={jobsQ.isPending}
          jobsFailed={jobsQ.isError && !jobsQ.data}
          now={now}
        />
        <JobsPanel
          jobs={jobsQ.data ? jobs : undefined}
          libs={libs}
          loading={jobsQ.isPending}
          failed={jobsQ.isError}
          quiet={failed}
          onRetry={retry}
          now={now}
        />
      </div>

      {openRow && (
        <LiveLibraryDrawer
          library={openRow.lib}
          jobs={jobs}
          scan={openRow.scan}
          counts={counts.get(openRow.lib.id)}
          now={now}
          initialSection={open?.section}
          onClose={() => setOpen(null)}
        />
      )}

      {removeTargets.length > 0 && (
        <ConfirmDialog
          layer="page"
          title={`Remove ${removeWord}?`}
          confirmLabel={`Remove ${removeWord}`}
          pendingLabel="Removing…"
          pending={removeSelected.isPending}
          onConfirm={confirmRemove}
          onCancel={closeRemove}
          returnFocus={selectAll}
        >
          <ul className="confirm-names">
            {removeItems.map((item) => <li key={item.id}>{item.name}</li>)}
          </ul>
          <p>The libraries leave KOW and their files stop being tracked. The files on disk stay where they are.</p>
          {removeFailures.length > 0 && (
            <div className="confirm-error" role="alert">
              <p>Not removed:</p>
              <ul>
                {removeFailures.map((failure) => (
                  <li key={failure.id}>
                    {removeItems.find((item) => item.id === failure.id)?.name ?? failure.id} — {mutationMessage(failure.error, 'delete')}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </ConfirmDialog>
      )}

      {adding && (
        <CreateLibraryDrawer
          onClose={() => setAdding(false)}
          onCreated={(lib: Library) => {
            setAdding(false)
            toast(`Added ${lib.name}.`)
          }}
        />
      )}
    </div>
  )
}
