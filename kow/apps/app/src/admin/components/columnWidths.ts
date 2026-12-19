/* The width rule of `DataTable`, with no screen. Every number is in CSS px. */

/** The narrowest a column can be dragged when it names no minimum of its own. */
export const MIN_RESIZE = 48
/** How far a column at its default width may shrink to let the table fit, when it names no minimum. */
const SHRINK_TO = 0.75

export interface ColumnSpec {
  id: string
  /** Absent: the column takes what the others leave (the main column). */
  defaultWidth?: number
  minWidth?: number
  /** The column never gives up width: it is pinned, or it cannot be resized. */
  rigid?: boolean
}

/** A width a person dragged. `room` is how wide the table's box was then; a width saved before rooms were kept has none. */
export interface SavedWidth { width: number; room?: number }

export interface ColumnWidths { widths: Map<string, number>; total: number }

/**
 * The width of every shown column in a box of `room` px (0: not measured yet).
 *
 * - A column keeps the width a person gave it. The main column's one holds for the box it was made in: in a narrower
 *   box it gives up the difference first, so a width from a large screen never hides the columns on a smaller one. A
 *   saved width of the main column with no `room` is not used: older versions stored the width it happened to have when
 *   another column was dragged.
 * - The main column takes what is left, and never less than its minimum.
 * - When that is still too wide, the sized columns shrink, each in proportion to what it has over its minimum. A width
 *   that a person made in a box of this size or a smaller one stays, so they can have a table that scrolls; with
 *   `shrinkSaved` it gives up width too. Only then does the table scroll.
 * - When every column is sized and the box has room over, the last one before the pinned column takes it.
 */
export function columnWidths(columns: readonly ColumnSpec[], saved: (id: string) => SavedWidth | undefined, room: number, shrinkSaved = false): ColumnWidths {
  const widths = new Map<string, number>()
  const main: ColumnSpec[] = []
  const canGive = new Set<string>()
  const least = (column: ColumnSpec) => column.minWidth ?? MIN_RESIZE
  for (const column of columns) {
    const own = saved(column.id)
    if (column.defaultWidth !== undefined) {
      widths.set(column.id, own?.width ?? column.defaultWidth)
      if (!own || own.room === undefined || own.room > room) canGive.add(column.id)
    } else if (own?.room !== undefined) {
      const lost = room > 0 ? Math.max(0, own.room - room) : 0
      widths.set(column.id, Math.max(least(column), own.width - lost))
    } else main.push(column)
  }
  const sum = () => [...widths.values()].reduce((a, b) => a + b, 0)

  const spare = Math.max(0, room - sum())
  for (const column of main) widths.set(column.id, Math.max(least(column), Math.floor(spare / main.length)))

  if (room > 0 && sum() > room) {
    const give = columns
      .filter((column) => !column.rigid && !main.includes(column) && (shrinkSaved || canGive.has(column.id)))
      .map((column) => {
        const width = widths.get(column.id) ?? 0
        const floor = column.minWidth ?? Math.max(MIN_RESIZE, Math.round((column.defaultWidth ?? 0) * SHRINK_TO))
        return { id: column.id, width, slack: Math.max(0, width - floor) }
      })
    const slack = give.reduce((total, each) => total + each.slack, 0)
    const take = Math.min(sum() - room, slack)
    const cuts = give.map((each) => (take > 0 ? Math.floor((each.slack * take) / slack) : 0))
    // The pixels the rounding leaves go one each to the columns in order.
    let left = take - cuts.reduce((total, cut) => total + cut, 0)
    give.forEach((each, index) => {
      let cut = cuts[index] ?? 0
      if (left > 0 && cut < each.slack) { cut += 1; left -= 1 }
      widths.set(each.id, each.width - cut)
    })
  }

  const total = sum()
  const last = columns.filter((column) => !column.rigid).at(-1)
  if (main.length === 0 && last && room > total) {
    widths.set(last.id, (widths.get(last.id) ?? 0) + room - total)
    return { widths, total: room }
  }
  return { widths, total }
}

/** The widths of a drag in progress: each column is held at the one given. */
export function heldWidths(entries: [string, number][]): ColumnWidths {
  return { widths: new Map(entries), total: entries.reduce((sum, [, width]) => sum + width, 0) }
}
