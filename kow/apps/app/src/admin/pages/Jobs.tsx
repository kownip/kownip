import { useCallback, useEffect, useMemo, useState } from 'react'
import { useNavigate } from '../router'
import { useCancelJob, useCancelJobs, useJobs, useRerunJob } from '../api/queries/jobs'
import { useLibraries } from '../api/queries/libraries'
import {
  ChevronIcon,
  CloseIcon,
  ErrorIcon,
  FilterIcon,
  GearIcon,
  SelectAllIcon,
  SelectModeIcon,
  StopIcon,
  Menu,
  type MenuEntry,
  useNow, ErrorPanel, EmptyState
} from '@kow/shared'
import { Tip, Toolbar, ToolDivider, ToolGroup } from '../components/Toolbar'
import { localStorageTablePrefs, useTablePrefs } from '../components/tablePrefs'
import { ADMIN_KEYS, ADMIN_TABLES } from '../storageKeys'
import { useRowSelection } from '../hooks/useRowSelection'
import { QueueCard } from './QueueCard'
import { RunningJobs } from './RunningJobs'
import { ScheduledJobs } from './ScheduledJobs'
import { JOB_COLUMNS, JobsTable } from './JobsTable'
import {
  FILTER_GROUPS,
  FILTER_LABEL,
  hadNothingToDo,
  matchesFilter,
  type JobFilter,
  type JobRow,
} from './jobsModel'
import { hms } from './librariesModel'
import './pages.css'
import './Libraries.css'
import { SettingsToggle } from '../components/SettingsToggle'
import { SectionGear } from '../components/SectionNav'
import { JOBS_PATH, JOBS_SETTINGS } from '../components/navItems'
import './Jobs.css'

const TABLE_STORE = localStorageTablePrefs(ADMIN_TABLES.jobs)
const DEFAULT_HIDDEN = JOB_COLUMNS.filter((column) => column.defaultHidden).map((column) => column.id)

/** Jobs on a page: history gets long, so a pager sits under the table. */
const JOB_PAGE_SIZES = [10, 25, 50, 100, 'all'] as const
type JobPageSize = (typeof JOB_PAGE_SIZES)[number]

/** Whether jobs that had nothing to do stay out of the table. On unless the user turned it off. */
function readHideIdle(): boolean {
  try {
    return localStorage.getItem(ADMIN_KEYS.jobsHideIdle) !== 'false'
  } catch {
    return true
  }
}

const jobWord = (n: number) => `${n} ${n === 1 ? 'job' : 'jobs'}`

export function Jobs() {
  const now = useNow(1000)
  const navigate = useNavigate()
  const jobsQ = useJobs()
  const libsQ = useLibraries()
  const cancel = useCancelJob()
  const cancelMany = useCancelJobs()
  const rerun = useRerunJob()
  const tablePrefs = useTablePrefs(TABLE_STORE, DEFAULT_HIDDEN)
  const [filter, setFilter] = useState<JobFilter>('all')
  const [hideIdle, setHideIdle] = useState(readHideIdle)
  const toggleHideIdle = () => {
    const next = !hideIdle
    setHideIdle(next)
    setPage(0)
    try {
      localStorage.setItem(ADMIN_KEYS.jobsHideIdle, String(next))
    } catch {
      // Storage is off: the choice lasts until the page closes.
    }
  }
  // Which page of jobs shows: the table owns the rows, the toolbar's arrows turn the page.
  const [page, setPage] = useState(0)
  const [pageSize, setPageSize] = useState<JobPageSize>(10)
  const [pages, setPages] = useState(1)
  const here = Math.min(page, pages - 1)
  const sizeItems: MenuEntry[] = JOB_PAGE_SIZES.map((size) => ({
    label: size === 'all' ? 'Unlimited' : `${size} per page`,
    checked: size === pageSize,
    onSelect: () => {
      setPageSize(size)
      setPage(0)
    },
  }))

  const rows: JobRow[] = useMemo(() => {
    const libraries = new Map((libsQ.data?.items ?? []).map((lib) => [lib.id, lib]))
    return (jobsQ.data?.items ?? []).map((job) => ({ job, library: libraries.get(job.key) }))
  }, [jobsQ.data, libsQ.data])

  const shown = rows.filter((r) => matchesFilter(r.job, filter) && !(hideIdle && hadNothingToDo(r.job)))
  const select = useRowSelection(shown.map((r) => r.job.id))
  const selectedCount = select.selection.size
  const runningSelected = shown.filter((r) => select.selection.has(r.job.id) && r.job.state === 'running')
  const runningNow = rows.filter((r) => r.job.state === 'running').length

  // Select mode is its own state, exactly as on Libraries: entered by the toolbar's select-mode
  // button or a long press, and left by the clear/× control or Escape. Deselecting the last row
  // does not leave it, and a selection never turns the mode on behind the user's back.
  const [selecting, setSelecting] = useState(false)
  const allVisibleSelected = shown.length > 0 && select.allVisibleSelected
  const longPressRow = (id: string) => {
    setSelecting(true)
    select.selectRow(id, { shift: false, meta: false, ctrl: false })
  }

  const loading = jobsQ.isPending
  const failed = jobsQ.isError && !jobsQ.data
  const stale = jobsQ.isError && !!jobsQ.data
  const lastGood = jobsQ.dataUpdatedAt ? new Date(jobsQ.dataUpdatedAt) : undefined
  const retry = () => { void jobsQ.refetch(); void libsQ.refetch() }

  const cancelSelection = () => {
    const ids = runningSelected.map((r) => r.job.id)
    if (ids.length === 0 || cancelMany.isPending) return
    cancelMany.mutate(ids, { onSuccess: () => select.clear() })
  }

  const clearRows = select.clear
  const clearSelection = useCallback(() => {
    setSelecting(false)
    clearRows()
  }, [clearRows])

  // Escape leaves select mode, unless a menu or dialog is open (each closes itself) or the press
  // belongs to a text field. Capture phase, and the press is marked handled, so the shell's
  // Escape-to-leave does not also fire.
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

  // The one button in the select-all slot: off, it enters select mode with nothing selected. On, it
  // selects every visible job, or clears that selection, and stays in the mode either way.
  const toggleSelectMode = () => {
    if (!selecting) setSelecting(true)
    else select.toggleAllVisible()
  }

  const count = (id: JobFilter) => rows.filter((r) => matchesFilter(r.job, id)).length
  const filterItems: MenuEntry[] = []
  FILTER_GROUPS.forEach((group, index) => {
    if (index > 0) filterItems.push('separator')
    for (const id of group) {
      filterItems.push({
        label: `${FILTER_LABEL[id]} (${count(id)})`,
        onSelect: () => {
          setFilter(id)
          setPage(0)
        },
        checked: filter === id,
      })
    }
  })
  filterItems.push('separator', { label: 'Hide jobs with nothing to do', toggle: true, checked: hideIdle, onSelect: toggleHideIdle })
  const filterLabel = filter === 'all' ? 'Filter jobs' : `Filter: ${FILTER_LABEL[filter]}`

  const columnChoices = JOB_COLUMNS.filter((column) => column.hideable !== false)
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

  const jobsWord = jobWord(shown.length)
  const selectButtonLabel = !selecting
    ? 'Select mode'
    : shown.length === 0
      ? 'Select all jobs'
      : allVisibleSelected
        ? `Deselect all ${jobsWord}`
        : `Select all ${jobsWord}`
  const cancelLabel = `Cancel ${jobWord(runningSelected.length)} running`
  const resultCount = [
    filter === 'all' && shown.length === rows.length ? jobWord(shown.length) : `${shown.length} of ${jobWord(rows.length)}`,
    runningNow > 0 ? `${runningNow} running` : undefined,
  ].filter(Boolean).join(' · ')

  const table = (items: JobRow[], skeleton = false) => (
    <JobsTable
      rows={items}
      now={now}
      selectedIds={select.selection}
      runningSelected={runningSelected.length}
      prefs={tablePrefs}
      loading={skeleton}
      onRowSelect={select.selectRow}
      onRowLongPress={longPressRow}
      selecting={selecting}
      onOrderChange={select.rememberOrder}
      actions={{ onOpen: (id) => navigate(`/jobs/${id}`), onCancel: (id) => cancel.mutate(id), onRerun: (job) => rerun.mutate(job) }}
      bulk={{ onCancel: cancelSelection }}
      pageSize={skeleton || pageSize === 'all' ? undefined : pageSize}
      pagerExtra={skeleton ? undefined : (
        <Menu
          label="Jobs per page"
          triggerClassName="pager-size"
          triggerTitle="Jobs per page"
          selection="single"
          items={sizeItems}
        >
          {pageSize === 'all' ? 'Unlimited' : `${pageSize} per page`}
        </Menu>
      )}
      page={page}
      onPageChange={setPage}
      onPagesChange={setPages}
    />
  )

  return (
    <div className="list-page page-head">
      <div className="kow-page-title">
        <h1>Jobs</h1>
        <SettingsToggle open={false} page={JOBS_PATH} settings={JOBS_SETTINGS} title="Jobs settings" />
        <SectionGear page={JOBS_PATH} />
      </div>

      <div className="jobs-top">
        <RunningJobs rows={rows.filter((row) => row.job.state === 'running')} now={now} />
        <QueueCard />
      </div>

      {stale && (
        <div className="banner" role="alert">
          <ErrorIcon />
          <span>
            Can't reach kownip.{lastGood ? ` Last success ${hms(lastGood)}.` : ''} Showing that data, which is now stale.
          </span>
          <button className="btn" type="button" onClick={retry}>Retry</button>
        </div>
      )}

      <Toolbar
        label="Job actions"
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
            <span className="toolbar-note">Job history follows the server’s retention settings.</span>
          </>
        }
      >
        {selecting && (
          <>
            <ToolGroup bulk float>
              <span className="sel-count">{selectedCount} selected</span>
              <button
                type="button"
                className="icon-btn"
                aria-label={cancelLabel}
                disabled={runningSelected.length === 0 || cancelMany.isPending}
                onClick={cancelSelection}
              >
                <StopIcon />
                <Tip>{runningSelected.length === 0 ? 'None of the selected jobs are running' : cancelLabel}</Tip>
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
            {selectedCount > 0 ? `${jobWord(selectedCount)} selected` : 'Selection cleared'}
          </span>
        </ToolGroup>
        <ToolDivider />
        <ToolGroup>
          <Menu
            label="Filter jobs"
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
        </ToolGroup>
      </Toolbar>

      {loading ? (
        table([], true)
      ) : failed ? (
        <section aria-label="Jobs">
          <ErrorPanel error={jobsQ.error} title="Couldn't load the jobs" onRetry={retry} />
        </section>
      ) : rows.length === 0 ? (
        <section aria-label="Jobs">
          <EmptyState className="empty">No jobs since kownip started. Scans and metadata refreshes show up here.</EmptyState>
        </section>
      ) : shown.length === 0 ? (
        <EmptyState className="live-none" role="status">No job matches this view.</EmptyState>
      ) : (
        table(shown)
      )}

      <ScheduledJobs now={now} />
    </div>
  )
}
