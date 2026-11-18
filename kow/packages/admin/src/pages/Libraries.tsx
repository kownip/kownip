import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useNavigate } from '../router'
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
import {
  ConfirmDialog,
  Checkbox,
  AddIcon,
  ChevronIcon,
  CloseIcon,
  DotsIcon,
  ErrorIcon,
  FilterIcon,
  GearIcon,
  Keycap,
  RefreshIcon,
  ScanIcon,
  SelectAllIcon,
  SelectModeIcon,
  TrashIcon,
  Menu,
  type MenuEntry,
  useNow,
  mockMessage,
  useToast,
} from '@kow/shared'
import { Tip, Toolbar, ToolDivider, ToolGroup } from '../components/Toolbar'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { useGlobalSearch } from '../hooks/useGlobalSearch'
import { CreateLibraryWizard } from './CreateLibraryWizard'
import { LibraryEditDrawer, LibraryInfoDrawer } from './LiveLibraryDrawer'
import { LIBRARY_COLUMNS, LiveLibraryTable } from './LiveLibraryTable'
import { ActivityPanel, JobsPanel } from './LibraryPanels'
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

const SHORTCUTS = <>Press <Keycap>/</Keycap> to search. Press <Keycap>Escape</Keycap> to close a menu or leave the search field.</>

/** Libraries on a page: a comfortable list to scan, with a pager when there are more. */
const LIBRARY_PAGE_SIZES = [10, 25, 50, 100, 'all'] as const
type LibraryPageSize = (typeof LIBRARY_PAGE_SIZES)[number]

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

/** The page opens one drawer at a time: read-only info, or the edit form. Removing is a dialog. */
type DrawerMode = 'info' | 'edit'

export function Libraries() {
  const toast = useToast()
  const { query } = useGlobalSearch()
  const now = useNow()
  const libsQ = useLibraries()
  const jobsQ = useJobs()
  const dashQ = useDashboard()
  const navigate = useNavigate()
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
  // Which page of libraries shows, and how many there are: the table owns the rows, the toolbar's arrows turn the page.
  const [page, setPage] = useState(0)
  const [pageSize, setPageSize] = useState<LibraryPageSize>(10)
  const [pages, setPages] = useState(1)
  const here = Math.min(page, pages - 1)
  const sizeItems: MenuEntry[] = LIBRARY_PAGE_SIZES.map((size) => ({
    label: size === 'all' ? 'Unlimited' : `${size} per page`,
    checked: size === pageSize,
    onSelect: () => {
      setPageSize(size)
      setPage(0)
    },
  }))
  const [selection, setSelection] = useState<ReadonlySet<string>>(() => new Set())
  const [picked, setPicked] = useState<string | undefined>()
  const [open, setOpen] = useState<{ id: string; mode: DrawerMode } | null>(null)
  const [adding, setAdding] = useState(false)
  const [removeTargets, setRemoveTargets] = useState<string[]>([])
  const [removeScope, setRemoveScope] = useState<'one' | 'many'>('many')
  const [removeFailures, setRemoveFailures] = useState<BulkFailure[]>([])
  const [deleteFiles, setDeleteFiles] = useState(false)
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
  // Select mode is its own state, entered by the toolbar's select-mode button or a long press, and
  // left only by the clear control (or Escape). Deselecting the last row does not leave it, and a
  // selection never turns the mode on behind the user's back.
  const [selecting, setSelecting] = useState(false)
  const allVisibleSelected = shown.length > 0 && shown.every((r) => selection.has(r.lib.id))
  const librariesWord = libraryCount(shown.length)
  const selectButtonLabel = !selecting
    ? 'Select mode'
    : shown.length === 0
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

  const longPressRow = (id: string) => {
    setSelecting(true)
    selectRow(id, { shift: false, meta: false, ctrl: true })
  }

  // The one button in the select-all slot: off, it enters select mode with nothing selected. On, it
  // selects every visible row, or clears that selection, and stays in the mode either way.
  const toggleAllVisible = () => {
    setSelection((previous) => {
      const next = new Set(previous)
      if (allVisibleSelected) for (const row of shown) next.delete(row.lib.id)
      else for (const row of shown) next.add(row.lib.id)
      return next
    })
  }

  const toggleSelectMode = () => {
    if (!selecting) setSelecting(true)
    else toggleAllVisible()
  }

  const clearSelection = useCallback(() => {
    setSelecting(false)
    anchor.current = undefined
    setSelection(new Set<string>())
  }, [])

  // Escape leaves select mode, unless a menu or dialog is open (each closes itself) or the press
  // belongs to a field such as the header search. Capture phase, and the press is marked handled, so the shell's
  // Escape-to-leave does not also fire.
  useEffect(() => {
    if (!selecting) return
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return
      if (document.querySelector('[role="menu"], [role="dialog"], [role="alertdialog"]')) return
      const target = event.target instanceof Element ? event.target : null
      if (target?.closest('input, textarea, select, [contenteditable="true"]')) return
      event.preventDefault()
      clearSelection()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [selecting, clearSelection])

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

  const openRemove = (ids: string[], scope: 'one' | 'many') => {
    setRemoveFailures([])
    setRemoveScope(scope)
    setRemoveTargets(ids)
  }

  const closeRemove = () => {
    setRemoveFailures([])
    setRemoveTargets([])
    setDeleteFiles(false)
  }

  const confirmRemove = () => {
    removeSelected.mutate({ ids: removeTargets, deleteFiles }, {
      onSuccess: (outcome) => {
        if (outcome.failed.length === 0) {
          closeRemove()
          if (removeScope === 'many') clearSelection()
          return
        }
        // Keep the dialog open on the libraries that failed, and keep only those selected.
        const failedIds = outcome.failed.map((failure) => failure.id)
        setRemoveFailures(outcome.failed)
        setRemoveTargets(failedIds)
        if (removeScope === 'many') {
          setSelection(new Set(failedIds))
          anchor.current = undefined
        }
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
  // The marker is for a table that differs from its defaults, not for one that starts with columns hidden.
  const customised = columnChoices.some((column) => tablePrefs.isHidden(column.id) !== DEFAULT_HIDDEN.includes(column.id))
  const settingsLabel = !customised
    ? 'Table settings'
    : `Table settings: ${hiddenColumns} of ${columnChoices.length} columns hidden`
  const filterLabel = filter === 'all' ? 'Filter libraries' : `Filter: ${FILTER_LABEL[filter]}`

  const pick = (id: string, mode: DrawerMode) => {
    setPicked(id)
    setOpen({ id, mode })
  }

  const selectedWord = `${selectedCount} ${selectedCount === 1 ? 'selected library' : 'selected libraries'}`
  const bulkAction = (label: string) => `${label} ${selectedWord}`

  const removeItems = removeTargets.map((id) => ({
    id,
    name: libs.find((lib) => lib.id === id)?.name ?? id,
  }))
  const removeCount = removeTargets.length
  // Files can only be deleted where moss can write; one read-only library in the batch turns the option off.
  const canDeleteFiles = removeTargets.every((id) => libs.find((lib) => lib.id === id)?.can_delete_files === true)
  const deletingFiles = deleteFiles && canDeleteFiles
  const removeWord = libraryCount(removeCount)
  const removeSingle = removeScope === 'one' && removeCount === 1 ? removeItems[0]?.name : undefined
  const removeTitle = removeSingle ? `Remove ${removeSingle}?` : `Remove ${removeWord}?`
  const removeLabel = deletingFiles
    ? 'Delete library and files'
    : removeSingle ? 'Remove library' : `Remove ${removeWord}`

  const table = (items: LibraryRow[], skeleton = false) => (
    <LiveLibraryTable
      rows={items}
      counts={counts}
      now={now}
      selectedIds={selection}
      prefs={tablePrefs}
      loading={skeleton}
      onRowSelect={selectRow}
      onRowLongPress={longPressRow}
      selecting={selecting}
      onOrderChange={rememberOrder}
      pageSize={skeleton || pageSize === 'all' ? undefined : pageSize}
      pagerExtra={skeleton ? undefined : (
        <Menu
          label="Libraries per page"
          triggerClassName="pager-size"
          triggerTitle="Libraries per page"
          selection="single"
          items={sizeItems}
        >
          {pageSize === 'all' ? 'Unlimited' : `${pageSize} per page`}
        </Menu>
      )}
      page={page}
      onPageChange={setPage}
      onPagesChange={setPages}
      onOpen={(id) => navigate(`/libraries/${id}`)}
      onInfo={(id) => pick(id, 'info')}
      onEdit={(id) => pick(id, 'edit')}
      onRemove={(id) => openRemove([id], 'one')}
      onScan={(id) => scan.mutate(id)}
      onRefreshMetadata={(id) => refreshMetadata.mutate(id)}
      onCancel={(jobId) => cancel.mutate(jobId)}
      // These only run from the row menu's click handlers; the ref they touch is never read in render.
      // eslint-disable-next-line react-hooks/refs
      bulk={{ onScan: scanSelection, onRefreshMetadata: refreshSelection, onRemove: () => openRemove(selectedIds(), 'many') }}
    />
  )

  return (
    <div className="list-page page-head">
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

      <Toolbar
        label="Library actions"
        lead={
          <>
            <span className="count">{loading || failed ? '' : resultCount}</span>
            {!loading && !failed && pages > 1 && (
              <span className="lead-pager">
                <button type="button" className="icon-btn lead-prev" aria-label="Previous page" disabled={here === 0} onClick={() => setPage(here - 1)}><ChevronIcon /></button>
                <span className="lead-where" aria-live="polite">{here + 1} / {pages}</span>
                <button type="button" className="icon-btn lead-next" aria-label="Next page" disabled={here >= pages - 1} onClick={() => setPage(here + 1)}><ChevronIcon /></button>
              </span>
            )}
          </>
        }
      >
        {/* The tools: the selection's actions, the select-mode button, add, then the view tools and
            the page actions. A divider stands between two groups that both have something in them,
            so a closed select mode never leaves one on its own. */}
        {selecting && (
          <>
            <ToolGroup bulk float>
              <span className="sel-count">{selectedCount} selected</span>
              <button
                type="button"
                className="icon-btn"
                aria-label={bulkAction('Scan')}
                disabled={bulkPending || selectedCount === 0}
                onClick={scanSelection}
              >
                <ScanIcon />
                <Tip>{bulkAction('Scan')}</Tip>
              </button>
              <button
                type="button"
                className="icon-btn"
                aria-label={`Refresh metadata for ${selectedWord}`}
                disabled={bulkPending || selectedCount === 0}
                onClick={refreshSelection}
              >
                <RefreshIcon />
                <Tip>{`Refresh metadata for ${selectedWord}`}</Tip>
              </button>
              <button
                type="button"
                className="icon-btn"
                aria-label={bulkAction('Remove')}
                disabled={selectedCount === 0}
                onClick={() => openRemove(selectedIds(), 'many')}
              >
                <TrashIcon />
                <Tip>{bulkAction('Remove')}</Tip>
              </button>
              <button
                type="button"
                className="icon-btn bulk-clear"
                aria-label={selectedCount > 0 ? 'Clear selection' : 'Leave select mode'}
                onClick={clearSelection}
              >
                <CloseIcon />
                <Tip>{selectedCount > 0 ? 'Clear selection' : 'Leave select mode'}</Tip>
              </button>
            </ToolGroup>
            <ToolDivider />
          </>
        )}
        <ToolGroup bulk>
          <button
            ref={selectAll}
            type="button"
            className="icon-btn bulk-select"
            aria-label={selectButtonLabel}
            aria-pressed={selecting ? allVisibleSelected : false}
            disabled={shown.length === 0}
            onClick={toggleSelectMode}
          >
            {selecting ? <SelectAllIcon /> : <SelectModeIcon />}
            <Tip>{selectButtonLabel}</Tip>
          </button>
          <span className="sr" aria-live="polite">
            {selectedCount > 0 ? `${libraryCount(selectedCount)} selected` : 'Selection cleared'}
          </span>
        </ToolGroup>
        <ToolDivider />
        <ToolGroup>
          <button
            type="button"
            className="icon-btn add-btn"
            aria-label="Add library"
            onClick={() => setAdding(true)}
          >
            <AddIcon />
            <Tip>Add library</Tip>
          </button>
        </ToolGroup>
        <ToolDivider />
        <ToolGroup>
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
            triggerClassName={`icon-btn table-settings-btn${customised ? ' on' : ''}`}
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
        </ToolGroup>
      </Toolbar>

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

      {openRow && open?.mode === 'info' && (
        <LibraryInfoDrawer
          library={openRow.lib}
          jobs={jobs}
          scan={openRow.scan}
          counts={counts.get(openRow.lib.id)}
          now={now}
          onClose={() => setOpen(null)}
        />
      )}

      {openRow && open?.mode === 'edit' && (
        <LibraryEditDrawer library={openRow.lib} onClose={() => setOpen(null)} />
      )}

      {removeTargets.length > 0 && (
        <ConfirmDialog
          layer="page"
          tone="danger"
          title={removeTitle}
          confirmLabel={removeLabel}
          pendingLabel="Removing…"
          pending={removeSelected.isPending}
          onConfirm={confirmRemove}
          onCancel={closeRemove}
          returnFocus={selectAll}
        >
          <ul className="confirm-names">
            {removeItems.map((item) => <li key={item.id}>{item.name}</li>)}
          </ul>
          <p>
            {deletingFiles
              ? 'The library will be removed, and the files below it deleted from disk.'
              : removeTargets.length === 1
                ? 'The library will be removed, but its files on disk are not touched.'
                : 'The libraries will be removed, but their files on disk are not touched.'}
          </p>
          <div className="confirm-option">
            <Checkbox
              checked={deletingFiles}
              disabled={!canDeleteFiles || removeSelected.isPending}
              onChange={(e) => setDeleteFiles(e.target.checked)}
              label="Also delete the files from disk"
            />
            {!canDeleteFiles && (
              <span className="field-hint">
                {removeTargets.length === 1
                  ? "Kownip can't write to this folder, so it can't delete the files."
                  : "Kownip can't write to one of these folders, so it can't delete the files."}
              </span>
            )}
          </div>
          {deletingFiles && (
            <div className="confirm-warning" role="alert">
              <p>This can't be undone.</p>
              <p>The video files Kownip has found in {removeTargets.length === 1 ? 'this library' : 'these libraries'} are deleted from disk, along with any folders they leave empty. Other files stay.</p>
            </div>
          )}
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
        <CreateLibraryWizard
          onClose={() => setAdding(false)}
          onImported={(n) => toast(`Added ${n} ${n === 1 ? 'library' : 'libraries'}.`)}
          onCreated={(lib: Library) => {
            setAdding(false)
            toast(`Added ${lib.name}.`)
          }}
        />
      )}
    </div>
  )
}
