import type { ReactNode } from 'react'
import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react'
import { DataTable, type DataTableColumn } from './DataTable'
import { localStorageTablePrefs, useTablePrefs } from './tablePrefs'

interface Row {
  id: string
  name: string
  score?: number
  note: string
}

const COLUMNS: DataTableColumn<Row>[] = [
  { id: 'name', header: 'Name', minWidth: 140, hideable: false, render: (row) => row.name, sortValue: (row) => row.name },
  { id: 'score', header: 'Score', numeric: true, defaultWidth: 100, minWidth: 60, render: (row) => row.score ?? '—', sortValue: (row) => row.score },
  { id: 'note', header: 'Note', defaultHidden: true, render: (row) => row.note },
  { id: 'act', header: 'Actions', defaultWidth: 44, hideable: false, headerHidden: true, label: false, resizable: false, cellClassName: 'act', pinned: 'right', render: () => <button type="button">Menu</button> },
]
const DEFAULTS = COLUMNS.filter((column) => column.defaultHidden).map((column) => column.id)
const ROWS: Row[] = [
  { id: 'a', name: 'Beta', score: 2, note: 'B' },
  { id: 'b', name: 'Alpha', score: undefined, note: 'A' },
  { id: 'c', name: 'Gamma', score: 1, note: 'C' },
]

const store = localStorageTablePrefs('test.table')

function Toy({
  selected,
  onSelect,
  onOpen,
  onDoubleClick,
  onOrderChange,
  initialSort = { id: 'score', dir: 'asc' },
  pageSize,
  pagerExtra,
}: {
  selected?: ReadonlySet<string>
  onSelect?: (id: string, modifiers: { shift: boolean; meta: boolean; ctrl: boolean }) => void
  onOpen?: (id: string) => void
  onDoubleClick?: (id: string) => void
  onOrderChange?: (ids: string[]) => void
  initialSort?: { id: 'name' | 'score'; dir: 'asc' | 'desc' }
  pageSize?: number
  pagerExtra?: ReactNode
}) {
  const prefs = useTablePrefs(store, DEFAULTS)
  return (
    <>
      <button type="button" onClick={() => prefs.toggle('score')}>Hide score</button>
      <button type="button" onClick={() => prefs.toggle('note')}>Show note</button>
      <DataTable
        label="Toy"
        rows={ROWS}
        columns={COLUMNS}
        rowKey={(row) => row.id}
        initialSort={initialSort}
        prefs={prefs}
        selectedIds={selected}
        onRowSelect={onSelect}
        onRowOpen={onOpen}
        onRowDoubleClick={onDoubleClick}
        onOrderChange={onOrderChange}
        pageSize={pageSize}
        pagerExtra={pagerExtra}
      />
    </>
  )
}

const table = () => screen.getByRole('table', { name: 'Toy' })
const names = () => within(table()).getAllByRole('row').slice(1).map((row) => within(row).getAllByRole('cell')[0]?.textContent)

beforeEach(() => {
  localStorage.clear()
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

/** jsdom has no layout, so the wrapper width the observer would report is supplied by hand. */
function container(width: number) {
  const callbacks: ResizeObserverCallback[] = []
  class FakeObserver {
    private callback: ResizeObserverCallback
    constructor(callback: ResizeObserverCallback) {
      this.callback = callback
      callbacks.push(callback)
    }
    observe() {
      this.report(width)
    }
    unobserve() {}
    disconnect() {}
    report(next: number) {
      this.callback(
        [{ contentRect: { width: next } } as ResizeObserverEntry],
        this as unknown as ResizeObserver,
      )
    }
  }
  vi.stubGlobal('ResizeObserver', FakeObserver)
  return {
    resize(next: number) {
      for (const callback of callbacks) {
        callback([{ contentRect: { width: next } } as ResizeObserverEntry], {} as ResizeObserver)
      }
    },
  }
}

const rect = (width: number) => ({ width, height: 40, top: 0, left: 0, right: width, bottom: 40, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect
const colWidth = (id: string) => (table().querySelector(`col.col-${id}`) as HTMLElement).style.width
const savedWidths = () => (JSON.parse(localStorage.getItem('test.table') ?? '{}') as { widths?: Record<string, number> }).widths

test('sorts by a column and keeps undefined values last in both directions', () => {
  render(<Toy />)
  const score = () => within(table()).getByRole('columnheader', { name: 'Score' })

  expect(score()).toHaveAttribute('aria-sort', 'ascending')
  expect(names()).toEqual(['Gamma', 'Beta', 'Alpha'])

  fireEvent.click(within(score()).getByRole('button', { name: 'Score' }))
  expect(score()).toHaveAttribute('aria-sort', 'descending')
  expect(names()).toEqual(['Beta', 'Gamma', 'Alpha'])

  fireEvent.click(within(score()).getByRole('button', { name: 'Score' }))
  expect(score()).toHaveAttribute('aria-sort', 'ascending')
  expect(names()).toEqual(['Gamma', 'Beta', 'Alpha'])
})

test('the sort arrow appears only after the user picks a column', () => {
  render(<Toy initialSort={{ id: 'name', dir: 'asc' }} />)
  const name = () => within(table()).getByRole('columnheader', { name: 'Name' })

  expect(name()).toHaveAttribute('aria-sort', 'ascending')
  expect(name().querySelector('.arrow')).toBeNull()

  fireEvent.click(within(name()).getByRole('button', { name: 'Name' }))
  expect(name().querySelector('.arrow')).toHaveTextContent('↓')
  expect(name()).toHaveAttribute('aria-sort', 'descending')

  fireEvent.click(within(name()).getByRole('button', { name: 'Name' }))
  expect(name().querySelector('.arrow')).toHaveTextContent('↑')
  expect(name()).toHaveAttribute('aria-sort', 'ascending')

  // Choosing Score, then hiding it, falls back to Name's order without putting an arrow there.
  fireEvent.click(within(table()).getByRole('columnheader', { name: 'Score' }).querySelector('button')!)
  expect(within(table()).getByRole('columnheader', { name: 'Score' }).querySelector('.arrow')).toHaveTextContent('↑')
  fireEvent.click(screen.getByRole('button', { name: 'Hide score' }))
  expect(name()).toHaveAttribute('aria-sort', 'ascending')
  expect(name().querySelector('.arrow')).toBeNull()
})

test('hiding the active sort column falls back to the starting sort', () => {
  render(<Toy initialSort={{ id: 'name', dir: 'asc' }} />)
  fireEvent.click(within(table()).getByRole('columnheader', { name: 'Score' }).querySelector('button')!)
  expect(within(table()).getByRole('columnheader', { name: 'Score' })).toHaveAttribute('aria-sort', 'ascending')
  expect(names()).toEqual(['Gamma', 'Beta', 'Alpha'])

  fireEvent.click(screen.getByRole('button', { name: 'Hide score' }))
  expect(within(table()).queryByRole('columnheader', { name: 'Score' })).toBeNull()
  expect(within(table()).getByRole('columnheader', { name: 'Name' })).toHaveAttribute('aria-sort', 'ascending')
  expect(names()).toEqual(['Alpha', 'Beta', 'Gamma'])
})

test('a hidden column leaves the header and every row, and the choice is remembered', () => {
  const { unmount } = render(<Toy />)
  expect(within(table()).queryByRole('columnheader', { name: 'Note' })).toBeNull()
  expect(table().querySelectorAll('td')).toHaveLength(ROWS.length * 3)

  fireEvent.click(screen.getByRole('button', { name: 'Hide score' }))
  expect(within(table()).queryByRole('columnheader', { name: 'Score' })).toBeNull()
  expect(table().querySelectorAll('col.col-score')).toHaveLength(0)
  expect(table().querySelectorAll('td')).toHaveLength(ROWS.length * 2)

  unmount()
  render(<Toy />)
  expect(within(table()).queryByRole('columnheader', { name: 'Score' })).toBeNull()

  fireEvent.click(screen.getByRole('button', { name: 'Show note' }))
  expect(within(table()).getByRole('columnheader', { name: 'Note' })).toBeInTheDocument()
})

test('dragging a handle resizes the column, persists on release, and double-click resets it', () => {
  render(<Toy />)
  const handle = screen.getByRole('separator', { name: 'Resize Score column' })
  const col = () => table().querySelector('col.col-score') as HTMLElement

  expect(col().style.width).toBe('100px')
  expect(handle).toHaveAttribute('aria-valuenow', '100')

  fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: 200 })
  fireEvent.pointerMove(handle, { pointerId: 1, clientX: 260 })
  expect(col().style.width).toBe('160px')
  expect(handle).toHaveAttribute('aria-valuenow', '160')

  fireEvent.pointerUp(handle, { pointerId: 1, clientX: 260 })
  const saved = JSON.parse(localStorage.getItem('test.table') ?? '{}') as { widths?: Record<string, number> }
  expect(saved.widths?.score).toBe(160)

  fireEvent.doubleClick(handle)
  expect(col().style.width).toBe('100px')
  const reset = JSON.parse(localStorage.getItem('test.table') ?? '{}') as { widths?: Record<string, number> }
  expect(reset.widths?.score).toBeUndefined()
})

test('a plain click on a handle does not pin a width', () => {
  container(640)
  render(<Toy />)
  const handle = screen.getByRole('separator', { name: 'Resize Score column' })

  fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: 200 })
  fireEvent.pointerUp(handle, { pointerId: 1, clientX: 200 })

  expect(colWidth('score')).toBe('100px')
  expect(savedWidths()).toBeUndefined()
})

test('keyboard arrows resize and persist the chosen width', () => {
  container(640)
  render(<Toy />)
  const handle = screen.getByRole('separator', { name: 'Resize Score column' })

  fireEvent.keyDown(handle, { key: 'ArrowRight' })
  expect(colWidth('score')).toBe('108px')
  expect(savedWidths()?.score).toBe(108)

  fireEvent.keyDown(handle, { key: 'ArrowLeft', shiftKey: true })
  expect(colWidth('score')).toBe('76px')
  expect(savedWidths()?.score).toBe(76)
})

test('the table fills its wrapper, with the auto column taking the remainder', () => {
  container(640)
  render(<Toy />)

  expect(table().style.width).toBe('640px')
  expect(colWidth('name')).toBe('496px')
  expect(colWidth('score')).toBe('100px')
  expect(colWidth('act')).toBe('44px')
})

test('a pinned column is marked on every cell and only gets its edge when the table overflows', () => {
  container(640)
  render(<Toy />)
  const header = within(table()).getByRole('columnheader', { name: 'Actions' })
  const cells = table().querySelectorAll('td.act')

  expect(header).toHaveClass('pinned')
  expect(header).toHaveAttribute('data-pinned', 'right')
  expect(cells).toHaveLength(ROWS.length)
  for (const cell of cells) {
    expect(cell).toHaveClass('pinned')
    expect(cell).toHaveAttribute('data-pinned', 'right')
  }
  expect(table().parentElement).not.toHaveAttribute('data-overflow')
})

test('a pinned column keeps its 44px width while another column is widened into overflow', () => {
  container(640)
  render(<Toy />)
  const handle = screen.getByRole('separator', { name: 'Resize Score column' })
  const actionsWidth = colWidth('act')

  fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: 200 })
  fireEvent.pointerMove(handle, { pointerId: 1, clientX: 1200 })

  expect(table().parentElement).toHaveAttribute('data-overflow')
  expect(actionsWidth).toBe('44px')
  expect(colWidth('act')).toBe('44px')
  expect(within(table()).getAllByRole('button', { name: 'Menu' })).toHaveLength(ROWS.length)
  fireEvent.pointerUp(handle, { pointerId: 1, clientX: 1200 })
})

test('the remainder follows the wrapper when it resizes', () => {
  const wrapper = container(640)
  render(<Toy />)
  expect(colWidth('name')).toBe('496px')

  act(() => wrapper.resize(800))
  expect(colWidth('name')).toBe('656px')
  expect(table().style.width).toBe('800px')
})

test('widening a right-hand column moves the columns after it and keeps the auto column where it was', () => {
  container(640)
  render(<Toy />)
  const handle = screen.getByRole('separator', { name: 'Resize Score column' })
  const actionsWidth = colWidth('act')

  fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: 200 })
  fireEvent.pointerMove(handle, { pointerId: 1, clientX: 300 })
  expect(colWidth('score')).toBe('200px')
  expect(colWidth('name')).toBe('496px')
  expect(colWidth('act')).toBe(actionsWidth)
  expect(table().style.width).toBe('740px')
  expect(savedWidths()?.score).toBeUndefined() // the drag in progress is not persisted
  fireEvent.pointerUp(handle, { pointerId: 1, clientX: 300 })

  // Released: both widths are kept, so nothing snaps back and the wrapper scrolls the overflow.
  expect(savedWidths()?.score).toBe(200)
  expect(savedWidths()?.name).toBe(496)
  expect(colWidth('name')).toBe('496px')
  expect(table().style.width).toBe('740px')
})

test('a resized auto column keeps its stored width instead of the remainder', () => {
  container(640)
  render(<Toy />)
  const header = within(table()).getByRole('columnheader', { name: 'Name' })
  header.getBoundingClientRect = () => rect(496)
  const handle = within(header).getByRole('separator', { name: 'Resize Name column' })

  fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: 400 })
  fireEvent.pointerMove(handle, { pointerId: 1, clientX: 440 })
  expect(colWidth('name')).toBe('536px')
  expect(table().style.width).toBe('680px')

  fireEvent.pointerUp(handle, { pointerId: 1, clientX: 440 })
  expect(savedWidths()?.name).toBe(536)
  expect(table().style.width).toBe('680px')
})

test('stored preferences cannot hide a required column', () => {
  localStorage.setItem('test.table', JSON.stringify({ v: 1, hidden: ['name', 'act'], widths: {} }))
  render(<Toy />)

  expect(within(table()).getByRole('columnheader', { name: 'Name' })).toBeInTheDocument()
  expect(within(table()).getByRole('columnheader', { name: 'Actions' })).toBeInTheDocument()
  expect(within(table()).getByText('Beta')).toBeInTheDocument()
})

test('rows report selection and open only when the row itself is the target', () => {
  const select = vi.fn()
  const open = vi.fn()
  const double = vi.fn()
  render(<Toy selected={new Set(['a'])} onSelect={select} onOpen={open} onDoubleClick={double} />)

  const beta = within(table()).getByText('Beta').closest('tr')!
  expect(beta).toHaveAttribute('data-selected')
  expect(beta).toHaveAttribute('tabindex', '0')

  fireEvent.click(within(beta).getAllByRole('cell')[0]!)
  expect(select).toHaveBeenLastCalledWith('a', { shift: false, meta: false, ctrl: false })

  fireEvent.keyDown(beta, { key: ' ' })
  expect(select).toHaveBeenLastCalledWith('a', { shift: false, meta: false, ctrl: false })
  fireEvent.keyDown(beta, { key: 'Enter' })
  expect(open).toHaveBeenCalledWith('a')
  fireEvent.doubleClick(beta)
  expect(double).toHaveBeenCalledWith('a')

  select.mockClear()
  fireEvent.click(within(beta).getByRole('button', { name: 'Menu' }))
  expect(select).not.toHaveBeenCalled()
})

test('a selected row carries a hidden Selected marker and an unselected row does not', () => {
  render(<Toy selected={new Set(['a'])} onSelect={() => {}} />)

  const beta = within(table()).getByText('Beta').closest('tr')!
  const alpha = within(table()).getByText('Alpha').closest('tr')!

  expect(beta).toHaveAttribute('data-selected')
  expect(within(beta).getByText('Selected')).toHaveClass('sr')
  expect(alpha).not.toHaveAttribute('data-selected')
  expect(within(alpha).queryByText('Selected')).toBeNull()
})

test('the second click of a double-click does not toggle selection again', () => {
  const select = vi.fn()
  const double = vi.fn()
  render(<Toy selected={new Set(['a'])} onSelect={select} onOpen={() => {}} onDoubleClick={double} />)

  const beta = within(table()).getByText('Beta').closest('tr')!
  fireEvent.click(beta, { detail: 1 })
  fireEvent.click(beta, { detail: 2 })
  fireEvent.doubleClick(beta)

  expect(select).toHaveBeenCalledTimes(1)
  expect(double).toHaveBeenCalledWith('a')
})

test('reports the visible row order after sorting', () => {
  const orders: string[][] = []
  render(<Toy onOrderChange={(ids) => orders.push(ids)} />)
  expect(orders.at(-1)).toEqual(['c', 'a', 'b'])

  fireEvent.click(within(table()).getByRole('columnheader', { name: 'Name' }).querySelector('button')!)
  expect(orders.at(-1)).toEqual(['b', 'a', 'c'])
})

test('a page size sorts first and pages after, with a pager below', () => {
  render(<Toy pageSize={2} initialSort={{ id: 'name', dir: 'asc' }} />)
  expect(names()).toEqual(['Alpha', 'Beta'])
  expect(screen.getByText('Page 1 of 2')).toBeInTheDocument()
  fireEvent.click(screen.getByRole('button', { name: /Next/ }))
  expect(names()).toEqual(['Gamma'])
  expect(screen.getByText('Page 2 of 2')).toBeInTheDocument()
  // A new sort starts again at the first page, and the sort spans every page.
  fireEvent.click(within(within(table()).getByRole('columnheader', { name: 'Name' })).getByRole('button', { name: 'Name' }))
  expect(names()).toEqual(['Gamma', 'Beta'])
  expect(screen.getByText('Page 1 of 2')).toBeInTheDocument()
})

test('a pager extra shows beside the pager, and alone when there is no page size', () => {
  const { rerender } = render(<Toy pageSize={2} pagerExtra={<button type="button">Size</button>} />)
  expect(screen.getByRole('button', { name: 'Size' })).toBeInTheDocument()
  expect(screen.getByText('Page 1 of 2')).toBeInTheDocument()
  rerender(<Toy pagerExtra={<button type="button">Size</button>} />)
  expect(screen.getByRole('button', { name: 'Size' })).toBeInTheDocument()
  expect(screen.queryByText(/Page 1 of/)).toBeNull()
})

test('without a page size there is no pager', () => {
  render(<Toy />)
  expect(screen.queryByRole('navigation', { name: 'Toy pages' })).toBeNull()
})
