/* A column-driven table: sorting, column resizing and column visibility live here so every page
   gets the same behaviour from a column list and a prefs key. Rows can report selection and open
   actions, but the page decides what those mean, which keeps this file free of page code. */

/* eslint-disable jsx-a11y/no-noninteractive-tabindex, jsx-a11y/no-noninteractive-element-interactions --
   a focusable role="separator" is an ARIA window splitter, and a selectable table row is a standard
   grid affordance; both need keys and focus even though the elements are not natively interactive. */

import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from 'react'
import './DataTable.css'
import type { TablePrefsController } from './tablePrefs'

export type SortDir = 'asc' | 'desc'

export interface DataTableColumn<Row, Id extends string = string> {
  id: Id
  header: string
  /** Tooltip on the header cell (for example "moss does not report size yet"). */
  headerTitle?: string
  numeric?: boolean
  /** Starting width in px; also what the double-click reset restores. Omit to take the slack. */
  defaultWidth?: number
  minWidth?: number
  /** false for Library and Actions: the column cannot be hidden. Default true. */
  hideable?: boolean
  /** Hidden until the user turns it on. Default false. */
  defaultHidden?: boolean
  /** Value used for sorting; undefined sorts last in both directions. Omit for no sorting. */
  sortValue?: (row: Row) => number | string | undefined
  render: (row: Row) => ReactNode
  /** Extra class on the td, so page-specific cell classes keep working. */
  cellClassName?: string
  /** Tooltip on the td (for example the full timestamp behind a relative one). */
  cellTitle?: (row: Row) => string | undefined
  /** data-label for the narrow card layout. Defaults to header; false omits the attribute. */
  label?: string | false
  /** Hide the header text visually; the accessible name is still `header`. */
  headerHidden?: boolean
  /** false for the actions column: no resize handle. Default true. */
  resizable?: boolean
  /** Keep this column at the table's edge while the other columns scroll behind it. */
  pinned?: 'right'
}

export interface DataTableProps<Row, Id extends string = string> {
  rows: Row[]
  columns: DataTableColumn<Row, Id>[]
  rowKey: (row: Row) => string
  /** Accessible name for the table. */
  label: string
  initialSort?: { id: Id; dir: SortDir }
  /** Persisted widths and hidden columns. The page owns the instance (see tablePrefs). */
  prefs: TablePrefsController
  /** Optional selection: click/Space reports, Enter opens. Omit and rows are not interactive. */
  selectedIds?: ReadonlySet<string>
  onRowSelect?: (id: string, modifiers: { shift: boolean; meta: boolean; ctrl: boolean }) => void
  onRowOpen?: (id: string) => void
  onRowDoubleClick?: (id: string) => void
  /** Reports the visible row keys in the order shown, after sorting. Used for shift ranges. */
  onOrderChange?: (ids: string[]) => void
  loading?: boolean
  loadingRows?: number
  rowClassName?: (row: Row) => string | undefined
  /** Extra class on the table, for the page's own cell styling. */
  className?: string
}

const MIN_RESIZE = 48
const MAX_RESIZE = 2000
/** How far before the pinned column the scrolling cells start to fade out. */
const EDGE_FADE = 56
/** The wide table layout, the only one that scrolls sideways (see DataTable.css). */
const WIDE_TABLE = '(min-width: 1321px)'

interface DragState {
  id: string
  startX: number
  startWidth: number
  width: number
}

export function DataTable<Row, Id extends string = string>({
  rows,
  columns,
  rowKey,
  label,
  initialSort,
  prefs,
  selectedIds,
  onRowSelect,
  onRowOpen,
  onRowDoubleClick,
  onOrderChange,
  loading = false,
  loadingRows = 3,
  rowClassName,
  className,
}: DataTableProps<Row, Id>) {
  const [sort, setSort] = useState<{ id: Id; dir: SortDir } | undefined>(() => initialSort)
  // The starting order is not a choice the user made, so it gets no arrow. `chosenSort` records the
  // column someone clicked; a fallback sort after hiding that column stays arrowless.
  const [chosenSort, setChosenSort] = useState<Id | undefined>()
  const [drag, setDrag] = useState<DragState | null>(null)
  const dragRef = useRef<DragState | null>(null)
  const scroll = useRef<HTMLDivElement>(null)
  const [containerWidth, setContainerWidth] = useState(0)

  // The table only needs a horizontal scrollbar when the columns outgrow their wrapper, so the
  // wrapper's own width is the one measurement this component needs. The observer's first callback
  // arrives with the layout, before paint.
  useLayoutEffect(() => {
    const element = scroll.current
    const Observer = typeof ResizeObserver === 'undefined' ? undefined : ResizeObserver
    if (!element || !Observer) return
    const observer = new Observer((entries) => {
      const width = entries[0]?.contentRect.width
      // Floor: a rounded-up width would make a full table overflow its wrapper by a fraction of a
      // pixel and grow a scrollbar the user did not ask for.
      if (width !== undefined) setContainerWidth(Math.floor(width))
    })
    observer.observe(element)
    return () => observer.disconnect()
  }, [])

  const hidden = new Set<string>()
  for (const column of columns) {
    // A required column cannot be hidden by stored preferences either; the menu has no control
    // that would bring it back.
    if (column.hideable !== false && prefs.isHidden(column.id)) hidden.add(column.id)
  }
  const visible = columns.filter((column) => !hidden.has(column.id))
  const sortable = new Set<string>()
  for (const column of visible) {
    if (column.sortValue) sortable.add(column.id)
  }

  // If the chosen column is gone, fall back to the page's starting sort, then to no sort.
  const effectiveSort =
    sort && sortable.has(sort.id)
      ? sort
      : initialSort && sortable.has(initialSort.id)
        ? initialSort
        : undefined
  const sortId = effectiveSort?.id
  const sortDir = effectiveSort?.dir

  const ordered = useMemo(() => {
    if (!sortId) return rows
    const column = columns.find((entry) => entry.id === sortId)
    const value = column?.sortValue
    if (!value) return rows
    const dir = sortDir === 'asc' ? 1 : -1
    return [...rows].sort((a, b) => {
      const av = value(a)
      const bv = value(b)
      if (av === undefined && bv === undefined) return 0
      if (av === undefined) return 1
      if (bv === undefined) return -1
      const cmp = typeof av === 'number' && typeof bv === 'number'
        ? av - bv
        : String(av).localeCompare(String(bv))
      return cmp * dir
    })
  }, [rows, columns, sortId, sortDir])

  const dragging = drag !== null
  useEffect(() => {
    if (!dragging) return
    document.body.classList.add('dt-resizing')
    return () => document.body.classList.remove('dt-resizing')
  }, [dragging])

  // The page needs the displayed order for a shift range. It is reported as a joined key so the
  // effect runs on a real order change rather than on every array identity.
  const orderKey = ordered.map((row) => rowKey(row)).join('\u0001')
  useEffect(() => {
    onOrderChange?.(orderKey ? orderKey.split('\u0001') : [])
  }, [orderKey, onOrderChange])

  const toggleSort = (id: Id) => {
    setChosenSort(id)
    const active = effectiveSort?.id === id ? effectiveSort : undefined
    setSort(active ? { id, dir: active.dir === 'asc' ? 'desc' : 'asc' } : { id, dir: 'asc' })
  }

  // Widths are explicit so `table-layout: fixed` never has to guess. A column with no specified
  // width (Library) takes whatever the others leave, and never less than its minimum; once it has
  // been resized it has a stored width and behaves like any other column.
  const widths = new Map<string, number>()
  let fixedSum = 0
  const autos: DataTableColumn<Row, Id>[] = []
  for (const column of visible) {
    const width = drag?.id === column.id ? drag.width : prefs.widthOf(column.id) ?? column.defaultWidth
    if (width === undefined) {
      autos.push(column)
    } else {
      widths.set(column.id, width)
      fixedSum += width
    }
  }
  const spare = Math.max(0, containerWidth - fixedSum)
  const share = autos.length > 0 ? Math.floor(spare / autos.length) : 0
  let tableWidth = fixedSum
  for (const column of autos) {
    const width = Math.max(column.minWidth ?? MIN_RESIZE, share)
    widths.set(column.id, width)
    tableWidth += width
  }

  const widthFor = (column: DataTableColumn<Row, Id>): number | undefined => widths.get(column.id)
  const measure = (element: HTMLElement, column: DataTableColumn<Row, Id>): number => {
    const measured = Math.round(element.parentElement?.getBoundingClientRect().width ?? 0)
    return prefs.widthOf(column.id) ?? column.defaultWidth ?? (measured > 0 ? measured : column.minWidth ?? MIN_RESIZE)
  }

  const startResize = (event: ReactPointerEvent<HTMLSpanElement>, column: DataTableColumn<Row, Id>) => {
    if (event.button !== 0) return
    event.preventDefault()
    event.stopPropagation()
    // Start from the width actually on screen: an auto column has no specified width, and the
    // browser is the only one that knows what it currently takes.
    const rendered = Math.round(event.currentTarget.parentElement?.getBoundingClientRect().width ?? 0)
    const startWidth = rendered > 0 ? rendered : measure(event.currentTarget, column)
    const next: DragState = { id: column.id, startX: event.clientX, startWidth, width: startWidth }
    dragRef.current = next
    setDrag(next)
    event.currentTarget.setPointerCapture?.(event.pointerId)
  }

  const moveResize = (event: ReactPointerEvent<HTMLSpanElement>, column: DataTableColumn<Row, Id>) => {
    const current = dragRef.current
    if (!current || current.id !== column.id) return
    const min = column.minWidth ?? MIN_RESIZE
    const width = Math.min(MAX_RESIZE, Math.max(min, Math.round(current.startWidth + event.clientX - current.startX)))
    const next = { ...current, width }
    dragRef.current = next
    setDrag(next)
  }

  const endResize = (event: ReactPointerEvent<HTMLSpanElement>, column: DataTableColumn<Row, Id>) => {
    const current = dragRef.current
    if (!current || current.id !== column.id) return
    event.preventDefault()
    // A plain click on the handle is not a resize: do not pin an auto-width column to a number.
    if (current.width !== current.startWidth) prefs.setWidth(column.id, current.width)
    dragRef.current = null
    setDrag(null)
    event.currentTarget.releasePointerCapture?.(event.pointerId)
  }

  const cancelResize = (event: ReactPointerEvent<HTMLSpanElement>) => {
    dragRef.current = null
    setDrag(null)
    event.currentTarget.releasePointerCapture?.(event.pointerId)
  }

  const resizeByKey = (event: ReactKeyboardEvent<HTMLSpanElement>, column: DataTableColumn<Row, Id>) => {
    if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return
    event.preventDefault()
    const current = measure(event.currentTarget, column)
    const step = event.shiftKey ? 32 : 8
    const next = current + (event.key === 'ArrowRight' ? step : -step)
    prefs.setWidth(column.id, Math.max(column.minWidth ?? MIN_RESIZE, next))
  }

  const interactive = onRowSelect !== undefined || onRowOpen !== undefined || onRowDoubleClick !== undefined
  const modifiers = (event: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean }) => ({
    shift: event.shiftKey,
    meta: event.metaKey,
    ctrl: event.ctrlKey,
  })
  // Only when the columns outgrow the wrapper does a pinned column need its own edge: at rest it
  // must look like any other cell.
  const overflowing = containerWidth > 0 && tableWidth > containerWidth

  // The pinned column has no ground of its own, so nothing may show behind it: every other cell is
  // faded out over the last EDGE_FADE px before the pinned column and clipped away from its left
  // edge on. The scroll position decides this per cell, so it is applied here rather than in CSS.
  const clipBehindPinned = () => {
    const wrap = scroll.current
    if (!wrap) return
    const cells = Array.from(wrap.querySelectorAll<HTMLElement>('th:not(.pinned), td:not(.pinned)'))
    const pin = wrap.querySelector<HTMLElement>('td.pinned, th.pinned')
    const wide = typeof window.matchMedia === 'function' && window.matchMedia(WIDE_TABLE).matches
    const pinLeft = pin && wide && wrap.hasAttribute('data-overflow') ? pin.getBoundingClientRect().left : undefined
    // Read every box first, then write, so the pass is one layout.
    const boxes = cells.map((cell) => (pinLeft === undefined ? null : cell.getBoundingClientRect()))
    cells.forEach((cell, index) => {
      const box = boxes[index]
      const fadeStart = pinLeft === undefined ? 0 : pinLeft - EDGE_FADE
      let mask = ''
      if (box && box.width > 0 && box.right > fadeStart) {
        const from = Math.max(0, fadeStart - box.left)
        const to = Math.max(from, pinLeft! - box.left)
        mask = `linear-gradient(to right, #000 ${from}px, transparent ${to}px)`
      }
      if (cell.style.maskImage !== mask) {
        cell.style.maskImage = mask
        cell.style.webkitMaskImage = mask
      }
    })
  }
  useLayoutEffect(clipBehindPinned)
  const cellClasses = (column: DataTableColumn<Row, Id>, extra?: string) =>
    [extra, column.numeric ? 'n' : '', column.pinned ? 'pinned' : ''].filter(Boolean).join(' ') || undefined

  return (
    <div
      className="dt-scroll"
      ref={scroll}
      data-overflow={overflowing ? '' : undefined}
      onScroll={clipBehindPinned}
    >
      <table
        className={className ? `dt ${className}` : 'dt'}
        aria-label={label}
        style={{ width: `${tableWidth}px` }}
      >
        <colgroup>
          {visible.map((column) => {
            const width = widthFor(column)
            return (
              <col
                key={column.id}
                className={`col-${column.id}`}
                style={width === undefined ? undefined : { width: `${width}px` }}
              />
            )
          })}
        </colgroup>
        <thead>
          <tr>
            {visible.map((column) => {
              const active = effectiveSort?.id === column.id
              return (
                <th
                  key={column.id}
                  className={cellClasses(column)}
                  data-pinned={column.pinned}
                  aria-label={column.header}
                  aria-sort={column.sortValue ? (active ? (sortDir === 'asc' ? 'ascending' : 'descending') : 'none') : undefined}
                >
                  {column.sortValue ? (
                    <button type="button" className="sort" title={column.headerTitle} onClick={() => toggleSort(column.id)}>
                      {column.headerHidden ? <span className="sr">{column.header}</span> : column.header}
                      {active && chosenSort === column.id && (
                        <span className="arrow" aria-hidden="true">{sortDir === 'asc' ? '↑' : '↓'}</span>
                      )}
                    </button>
                  ) : (
                    <span className={column.headerHidden ? 'sr' : undefined} title={column.headerTitle}>
                      {column.header}
                    </span>
                  )}
                  {column.resizable !== false && (
                    <span
                      className="resize"
                      role="separator"
                      aria-orientation="vertical"
                      aria-label={`Resize ${column.header} column`}
                      aria-valuemin={column.minWidth ?? MIN_RESIZE}
                      aria-valuemax={MAX_RESIZE}
                      aria-valuenow={widthFor(column)}
                      tabIndex={0}
                      onPointerDown={(event) => startResize(event, column)}
                      onPointerMove={(event) => moveResize(event, column)}
                      onPointerUp={(event) => endResize(event, column)}
                      onPointerCancel={cancelResize}
                      onDoubleClick={(event) => {
                        event.preventDefault()
                        prefs.resetWidth(column.id)
                      }}
                      onKeyDown={(event) => resizeByKey(event, column)}
                    />
                  )}
                </th>
              )
            })}
          </tr>
        </thead>
        <tbody>
          {loading &&
            Array.from({ length: loadingRows }, (_, index) => (
              <tr key={`skeleton-${index}`}>
                <td colSpan={Math.max(1, visible.length)}>
                  <span className="sk" style={{ width: '60%' }} />
                </td>
              </tr>
            ))}
          {ordered.map((row) => {
            const id = rowKey(row)
            const isSelected = selectedIds?.has(id) ?? false
            return (
              <tr
                key={id}
                className={rowClassName?.(row)}
                data-selected={isSelected ? '' : undefined}
                data-interactive={interactive ? '' : undefined}
                tabIndex={interactive ? 0 : undefined}
                onClick={(event) => {
                  // The first click of a double-click toggles; the second must not undo it.
                  if (event.detail > 1) return
                  if ((event.target as Element).closest('td.act')) return
                  onRowSelect?.(id, modifiers(event))
                }}
                onDoubleClick={(event) => {
                  if ((event.target as Element).closest('td.act')) return
                  onRowDoubleClick?.(id)
                }}
                onKeyDown={(event) => {
                  if (event.target !== event.currentTarget) return
                  if (event.key === 'Enter' && onRowOpen) {
                    event.preventDefault()
                    onRowOpen(id)
                  } else if (event.key === ' ' && onRowSelect) {
                    event.preventDefault()
                    onRowSelect(id, modifiers(event))
                  }
                }}
              >
                {visible.map((column, index) => (
                  <td
                    key={column.id}
                    className={cellClasses(column, column.cellClassName)}
                    data-pinned={column.pinned}
                    data-label={column.label === false ? undefined : column.label ?? column.header}
                    title={column.cellTitle?.(row)}
                  >
                    {/* A native table has no selection state on its rows, and role="grid" would
                        promise arrow-key navigation this table does not have. A row that is
                        selected says so in its first cell instead. */}
                    {index === 0 && isSelected && <span className="sr">Selected</span>}
                    {column.render(row)}
                  </td>
                ))}
              </tr>
            )
          })}
        </tbody>
      </table>
    </div>
  )
}
