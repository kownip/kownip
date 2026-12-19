import { describe, expect, test } from 'vitest'
import { columnWidths, type ColumnSpec, type SavedWidth } from './columnWidths'

/** The Jobs table's shape: a main column, many sized ones, and the pinned actions. */
const MANY: ColumnSpec[] = [
  { id: 'main', minWidth: 220 },
  ...[190, 158, 92, 150, 300, 152].map((defaultWidth, i) => ({ id: `c${i}`, defaultWidth })),
  { id: 'act', defaultWidth: 44, rigid: true },
]
const none = () => undefined
const given = (saved: Record<string, SavedWidth>) => (id: string) => saved[id]

describe.each([1068, 1560, 2850])('in a box of %i px', (room) => {
  test('the default widths fill the box and every column is in it', () => {
    const { widths, total } = columnWidths(MANY, none, room)
    expect(total).toBe(room)
    expect(widths.size).toBe(MANY.length)
    expect(widths.get('main')).toBeGreaterThanOrEqual(220)
    expect(widths.get('act')).toBe(44)
  })

  test('the width an older version saved for the main column changes nothing', () => {
    expect(columnWidths(MANY, given({ main: { width: 1250 } }), room)).toEqual(columnWidths(MANY, none, room))
  })

  test('widths an older version saved shrink like the defaults', () => {
    const { widths, total } = columnWidths(MANY, given({ main: { width: 1250 }, c0: { width: 320 } }), room)
    expect(total).toBe(room)
    expect(widths.get('c0')).toBeLessThanOrEqual(320)
  })

  test('a main column someone widened on a 2850 px box takes only its own room back', () => {
    const at = columnWidths(MANY, given({ main: { width: 1700, room: 2850 } }), room)
    expect(at.total).toBeLessThanOrEqual(room)
    expect(at.widths.get('main')).toBe(Math.max(220, 1700 - (2850 - room)))
  })
})

test('a column someone widened in this box keeps its width, and shrinks in a narrower one', () => {
  const wide = given({ c0: { width: 700, room: 1068 } })
  expect(columnWidths(MANY, wide, 1068).widths.get('c0')).toBe(700)
  expect(columnWidths(MANY, wide, 1068).total).toBeGreaterThan(1068)
  expect(columnWidths(MANY, given({ c0: { width: 700, room: 1560 } }), 1068).total).toBe(1068)
})

test('the box scrolls only when the minimums do not fit', () => {
  const least = columnWidths(MANY, none, 1)
  expect(columnWidths(MANY, none, least.total).total).toBe(least.total)
  expect(columnWidths(MANY, none, least.total - 1).total).toBe(least.total)
})

test('before the box is measured the columns have their default widths', () => {
  expect(columnWidths(MANY, none, 0).widths.get('c4')).toBe(300)
})
