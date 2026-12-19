import { describe, expect, test } from 'vitest'
import { MAX_WIDGETS, parseDashboard, type SavedWidget } from '../../../portalPrefs'
import { SIZES, WIDGET_IDS, isFigure, widgetDef, type WidgetSize } from './catalog'
import {
  DEFAULT_LAYOUT, addWidget, arrange, canAdd, chooseOption, gridAt, layoutOf, makeRoom, moveKey, pack, removeWidget, reorder, resizeWidget, shownList, sizesOn, snapSize, spanOf, toSaved, withKeys,
  type Cell, type Span,
} from './layout'

const shown = (list: readonly SavedWidget[], acquisition = false) => shownList(withKeys(list), acquisition)
const spans = (list: readonly SavedWidget[], columns: number) => shown(list, true).map((w) => spanOf(w, columns))

/** The free cells above the last row in use. */
function holes(items: readonly Span[], columns: number): number {
  const cells = pack(items, columns)
  const rows = Math.max(0, ...cells.map((c) => c.y + c.h))
  return rows * columns - cells.reduce((n, c) => n + c.w * c.h, 0)
}

test('every widget starts with a size it supports, and lists its sizes smallest first', () => {
  for (const id of WIDGET_IDS) {
    const { sizes, start, choice } = widgetDef(id)
    expect(sizes, id).toContain(start)
    expect([...sizes].sort((a, b) => SIZES.indexOf(a) - SIZES.indexOf(b)), id).toEqual(sizes)
    if (choice) expect(choice.options, id).toContain(choice.initial)
    // moss accepts the names
    expect(parseDashboard([{ id, size: start, ...(choice && { option: choice.initial }) }]), id).toHaveLength(1)
  }
})

test('the first layout has no hole on a phone, on a desktop and on a wide page', () => {
  for (const columns of [2, 4, 6]) expect(holes(spans(DEFAULT_LAYOUT, columns), columns), `${columns} columns`).toBe(0)
})

test('packing puts each widget in the first place where it fits, and a small one fills a hole', () => {
  const small = { w: 1, h: 1 }
  const large = { w: 2, h: 2 }
  const row = { w: 4, h: 1 }
  expect(pack([small, large, small], 4)).toEqual([
    { x: 0, y: 0, w: 1, h: 1 },
    { x: 1, y: 0, w: 2, h: 2 },
    { x: 3, y: 0, w: 1, h: 1 },
  ])
  // the row does not fit beside the first small one; the later small ones go back up into the hole
  expect(pack([small, row, small, small, small], 4).map(({ x, y }) => [x, y])).toEqual([[0, 0], [0, 1], [1, 0], [2, 0], [3, 0]])
  // a widget wider than the grid takes the whole width
  expect(pack([row], 2)).toEqual([{ x: 0, y: 0, w: 2, h: 1 }])
})

test('no two widgets share a cell, whatever the mix', () => {
  const list = WIDGET_IDS.flatMap((id) => widgetDef(id).sizes.map((size) => ({ id, size })))
  for (const columns of [2, 4, 6]) {
    const seen = new Set<string>()
    for (const c of pack(list.map((w) => spanOf(w, columns)), columns)) {
      expect(c.x + c.w).toBeLessThanOrEqual(columns)
      for (let y = c.y; y < c.y + c.h; y++) for (let x = c.x; x < c.x + c.w; x++) {
        expect(seen.has(`${x},${y}`)).toBe(false)
        seen.add(`${x},${y}`)
      }
    }
  }
})

test('a tall widget and a 3 by 2 one pack without a hole when small ones follow, and fit a phone', () => {
  const list: SavedWidget[] = [
    { id: 'playback', size: 'extra-large' }, { id: 'issues', size: 'tall' }, { id: 'ratings', size: 'tall' },
    ...['movies', 'shows'].map((id) => ({ id, size: 'small' })),
  ]
  expect(pack(spans(list, 6), 6)).toEqual([
    { x: 0, y: 0, w: 3, h: 2 }, { x: 3, y: 0, w: 1, h: 2 }, { x: 4, y: 0, w: 1, h: 2 }, { x: 5, y: 0, w: 1, h: 1 }, { x: 5, y: 1, w: 1, h: 1 },
  ])
  expect(pack(spans(list, 4), 4)).toEqual([
    { x: 0, y: 0, w: 3, h: 2 }, { x: 3, y: 0, w: 1, h: 2 }, { x: 0, y: 2, w: 1, h: 2 }, { x: 1, y: 2, w: 1, h: 1 }, { x: 2, y: 2, w: 1, h: 1 },
  ])
  // on a phone 3 by 2 is as broad as the page
  expect(pack(spans(list, 2), 2)[0]).toEqual({ x: 0, y: 0, w: 2, h: 2 })
  expect(holes(spans(list, 2), 2)).toBe(0)
})

test('the grid has 2, 4 and 6 columns, and a phone is not offered a size that looks like another one', () => {
  expect([390, 719, 720, 1399, 1400, 2867].map((width) => gridAt(width).columns)).toEqual([2, 2, 4, 4, 6, 6])
  expect(gridAt(720).cell).toBe((720 - 3 * 16) / 4)
  expect(sizesOn('playback', 4)).toEqual(['medium', 'large', 'extra-large', 'wide'])
  // 3 by 2 is 2 by 2 there; a full row is one row higher, so it stays
  expect(sizesOn('playback', 2)).toEqual(['medium', 'large', 'wide'])
  // the one it has stays in the list
  expect(sizesOn('playback', 2, 'extra-large')).toEqual(['medium', 'extra-large', 'wide'])
})

test('the corner snaps to the nearest size the widget has, and not back and forth on a border', () => {
  // issues: 1x1, 2x1, 1x2, 2x2
  expect(snapSize('issues', 4, { w: 1.2, h: 1.9 }, 'small')).toBe('tall')
  expect(snapSize('issues', 4, { w: 1.9, h: 1.1 }, 'small')).toBe('medium')
  expect(snapSize('issues', 4, { w: 2.6, h: 2.4 }, 'small')).toBe('large')
  // activity has no 1x2: the nearest one it has
  expect(snapSize('activity', 4, { w: 1, h: 2 }, 'large')).not.toBe('tall')
  // in the middle between two sizes the one on screen stays
  expect(snapSize('issues', 4, { w: 1.5, h: 1 }, 'small')).toBe('small')
  expect(snapSize('issues', 4, { w: 1.5, h: 1 }, 'medium')).toBe('medium')
  // two sizes that look the same on a phone
  expect(snapSize('playback', 2, { w: 2, h: 2 }, 'extra-large')).toBe('extra-large')
  expect(snapSize('playback', 2, { w: 2, h: 2 }, 'large')).toBe('large')
})

describe('making room for a held widget', () => {
  const centre = (c: Cell) => ({ x: c.x + c.w / 2, y: c.y + c.h / 2 })
  const setUp = (list: readonly SavedWidget[], columns: number) => {
    const items = shown(list)
    const order = items.map((w) => w.key)
    const sizes = new Map(items.map((w) => [w.key, spanOf(w, columns)]))
    return { order, sizes, home: arrange(order, sizes, columns) }
  }
  const movedBy = (a: ReadonlyMap<string, Cell>, b: ReadonlyMap<string, Cell>, but: string) =>
    [...a].filter(([key, c]) => key !== but && (c.x !== b.get(key)!.x || c.y !== b.get(key)!.y)).map(([key]) => key)

  test('a small one changes places with its neighbour, and nothing else moves', () => {
    for (const columns of [2, 4, 6]) {
      const { order, sizes, home } = setUp(DEFAULT_LAYOUT, columns)
      const next = makeRoom(order, sizes, columns, 'streams', sizes.get('streams')!, centre(home.get('egress-now')!), order)
      const cells = arrange(next, sizes, columns)
      expect(cells.get('streams')).toEqual(home.get('egress-now'))
      expect(movedBy(home, cells, 'streams'), `${columns} columns`).toEqual(['egress-now'])
    }
  })

  test('held over its own place it changes nothing, the saved order included', () => {
    for (const columns of [2, 4, 6]) {
      const { order, sizes, home } = setUp(DEFAULT_LAYOUT, columns)
      for (const key of order) expect(makeRoom(order, sizes, columns, key, sizes.get(key)!, centre(home.get(key)!), order), key).toEqual(order)
    }
  })

  test('held over a widget of its size it lands exactly there, and few others move', () => {
    for (const [columns, most] of [[2, 5], [4, 1], [6, 5]] as const) {
      const { order, sizes, home } = setUp(DEFAULT_LAYOUT, columns)
      for (const key of order) for (const other of order) {
        const span = sizes.get(key)!
        if (key === other || span.w !== sizes.get(other)!.w || span.h !== sizes.get(other)!.h) continue
        const next = makeRoom(order, sizes, columns, key, span, centre(home.get(other)!), order)
        expect([...next].sort()).toEqual([...order].sort())
        const cells = arrange(next, sizes, columns)
        expect(cells.get(key), `${key} over ${other}, ${columns} columns`).toEqual(home.get(other))
        expect(movedBy(home, cells, key).length, `${key} over ${other}, ${columns} columns`).toBeLessThanOrEqual(most)
      }
    }
  })

  test('a pointer that rests on a border between two places does not make the order flicker', () => {
    const { order, sizes, home } = setUp(DEFAULT_LAYOUT, 4)
    const a = centre(home.get('streams')!)
    const b = centre(home.get('egress-now')!)
    const span = sizes.get('streams')!
    for (const from of [a, b]) {
      for (let x = a.x; x <= b.x; x += 0.05) {
        let now = makeRoom(order, sizes, 4, 'streams', span, from, order)
        let changes = 0
        for (let n = 0; n < 12; n++) {
          const next = makeRoom(order, sizes, 4, 'streams', span, { x: x + (n % 2 ? 0.04 : -0.04), y: a.y }, now)
          if (next.join() !== now.join()) changes++
          now = next
        }
        expect(changes, `at ${x.toFixed(2)}`).toBeLessThanOrEqual(1)
      }
    }
  })

  test('what it gives does not depend on the way the pointer came', () => {
    const { order, sizes, home } = setUp(DEFAULT_LAYOUT, 6)
    const span = sizes.get('playback')!
    const end = centre(home.get('users')!)
    const along = ['top-titles', 'libraries', 'now-playing'].reduce((now, key) => makeRoom(order, sizes, 6, 'playback', span, centre(home.get(key)!), now), order)
    expect(makeRoom(order, sizes, 6, 'playback', span, end, along)).toEqual(makeRoom(order, sizes, 6, 'playback', span, end, order))
  })

  test('a widget that grows keeps its corner, and the others go around it', () => {
    const { order, sizes, home } = setUp([
      { id: 'issues', size: 'small' }, { id: 'movies', size: 'small' }, { id: 'shows', size: 'small' }, { id: 'storage', size: 'small' }, { id: 'disk', size: 'small' },
    ], 4)
    const span = { w: 2, h: 2 }
    const next = makeRoom(order, sizes, 4, 'issues', span, { x: 1, y: 1 }, order)
    const cells = arrange(next, new Map(sizes).set('issues', span), 4)
    expect(cells.get('issues')).toEqual({ x: 0, y: 0, w: 2, h: 2 })
    expect(movedBy(home, cells, 'issues')).not.toContain('storage')
  })
})

test('a saved layout keeps what it can read: damaged entries go, unknown widgets stay', () => {
  expect(parseDashboard({ id: 'playback' })).toBeUndefined()
  expect(parseDashboard('x')).toBeUndefined()
  expect(parseDashboard([
    { id: 'playback', size: 'large', option: '7d' }, null, 3, { id: 'egress' }, { id: 'a b', size: 'large' },
    { id: 'from-the-future', size: 'poster', option: 'x', more: 1 }, { id: 'users', size: 'large', option: { x: 1 } },
  ])).toEqual([
    { id: 'playback', size: 'large', option: '7d' }, { id: 'from-the-future', size: 'poster', option: 'x' }, { id: 'users', size: 'large' },
  ])
  expect(parseDashboard(Array.from({ length: 80 }, () => ({ id: 'egress', size: 'large' })))).toHaveLength(MAX_WIDGETS)
  expect(parseDashboard([])).toEqual([])
})

test('a widget this version does not know is skipped on the page and kept in the list through every change', () => {
  const future = { id: 'from-the-future', size: 'poster' }
  const list = withKeys([{ id: 'users', size: 'large' }, future, { id: 'egress', size: 'large' }])
  expect(shownList(list, true).map((w) => w.id)).toEqual(['users', 'egress'])
  let next = reorder(list, ['egress', 'users'])
  expect(next.map((w) => w.id)).toEqual(['egress', 'from-the-future', 'users'])
  next = addWidget(removeWidget(resizeWidget(next, 'users', 'small'), 'egress'), 'logs', 'medium')
  expect(toSaved(next)).toEqual([future, { id: 'users', size: 'small' }, { id: 'logs', size: 'medium' }])
})

test('a size or an option the widget does not have reads as one it has, and the saved one stays', () => {
  const list = withKeys([
    { id: 'decades', size: 'wide' }, { id: 'egress', size: 'large', option: '5y' }, { id: 'users', size: 'large', option: '7d' }, { id: 'first-play', size: 'poster' },
    { id: 'top-titles', size: 'small' },
  ])
  expect(shownList(list, false)).toEqual([
    { key: 'decades', id: 'decades', size: 'large', option: undefined },
    { key: 'egress', id: 'egress', size: 'large', option: '24h' },
    { key: 'users', id: 'users', size: 'large', option: undefined },
    { key: 'first-play', id: 'first-play', size: 'large', option: undefined },
    { key: 'top-titles', id: 'top-titles', size: 'medium', option: '7d' },
  ])
  expect(toSaved(list)[0]).toEqual({ id: 'decades', size: 'wide' })
})

test('every size a widget had before reads as a size it has', () => {
  for (const id of WIDGET_IDS) {
    for (const size of SIZES) expect(widgetDef(id).sizes, `${id} ${size}`).toContain(shown([{ id, size }], true)[0]!.size satisfies WidgetSize)
  }
})

const GLANCE = ['streams', 'egress-now', 'people', 'movies', 'shows', 'storage']
const HEALTH = ['version', 'uptime', 'database', 'providers', 'disk', 'problems']
const ids = (list: readonly SavedWidget[]) => list.map((w) => w.id)

test('At a glance and Server health of a saved layout become their figures, in their place', () => {
  const list = layoutOf([{ id: 'users', size: 'large' }, { id: 'glance', size: 'wide' }, { id: 'logs', size: 'medium' }, { id: 'health', size: 'wide' }], [])
  expect(ids(list)).toEqual(['users', ...GLANCE, 'logs', ...HEALTH])
  expect(list.filter((w) => isFigure(w.id as never)).every((w) => w.size === 'small')).toBe(true)
  // saved in the new form, it stays as it is
  expect(layoutOf(list, [])).toEqual(list)
  // the Small form of Server health was the number of problems
  expect(ids(layoutOf([{ id: 'health', size: 'small' }], []))).toEqual(['problems'])
})

test('a figure is not added twice, and a full page never loses a widget the person chose', () => {
  expect(ids(layoutOf([{ id: 'storage', size: 'small' }, { id: 'glance', size: 'wide' }, { id: 'glance', size: 'wide' }], []))).toEqual(['storage', ...GLANCE.slice(0, 5)])
  const full = [{ id: 'glance', size: 'wide' }, ...Array.from({ length: MAX_WIDGETS - 3 }, () => ({ id: 'egress', size: 'large' })), { id: 'users', size: 'large' }]
  const list = layoutOf(full, [])
  expect(list).toHaveLength(MAX_WIDGETS)
  expect(ids(list).slice(0, 3)).toEqual(['streams', 'egress-now', 'egress'])
  expect(list.at(-1)!.id).toBe('users')
})

test('the widgets of requests and downloads show only while acquisition is on, and keep their place', () => {
  const list = [{ id: 'downloads', size: 'medium' }, { id: 'users', size: 'large' }]
  expect(shown(list).map((w) => w.id)).toEqual(['users'])
  expect(shown(list, true).map((w) => w.id)).toEqual(['downloads', 'users'])
})

test('the old pins join the layout once each, at its end', () => {
  expect(layoutOf(null, [])).toEqual(DEFAULT_LAYOUT)
  expect(layoutOf(null, ['genres', 'viewing-time']).slice(DEFAULT_LAYOUT.length)).toEqual([{ id: 'genres', size: 'large' }, { id: 'viewing-time', size: 'large' }])
  expect(layoutOf([{ id: 'genres', size: 'medium' }], ['genres', 'ratings'])).toEqual([{ id: 'genres', size: 'medium' }, { id: 'ratings', size: 'large' }])
  // a person who removed every widget keeps an empty page
  expect(layoutOf([], [])).toEqual([])
})

test('only a widget with a choice is added twice, and the second one starts with another option', () => {
  const list = withKeys(DEFAULT_LAYOUT)
  expect(canAdd(list, 'users')).toBe(false)
  expect(addWidget(list, 'users', 'small')).toEqual(list)
  expect(canAdd(list, 'egress')).toBe(true)
  const twice = addWidget(list, 'egress', 'small')
  expect(twice.at(-1)).toEqual({ key: 'egress:2', id: 'egress', size: 'small', option: '1h' })
  // a removed key is free again, and a key is never used twice
  const again = addWidget(removeWidget(twice, 'egress'), 'egress', 'large')
  expect(new Set(again.map((w) => w.key)).size).toBe(again.length)
  const full = withKeys(Array.from({ length: MAX_WIDGETS }, () => ({ id: 'egress', size: 'small' })))
  expect(canAdd(full, 'egress')).toBe(false)
})

test('moving goes one place at a time and stops at the ends', () => {
  const keys = ['a', 'b', 'c']
  expect(moveKey(keys, 'b', 0)).toEqual(['b', 'a', 'c'])
  expect(moveKey(keys, 'b', 2)).toEqual(['a', 'c', 'b'])
  expect(moveKey(keys, 'a', -1)).toEqual(keys)
  expect(moveKey(keys, 'c', 9)).toEqual(keys)
  expect(moveKey(keys, 'x', 0)).toEqual(keys)
})

test('an option belongs to one widget of a kind', () => {
  const list = withKeys([{ id: 'egress', size: 'large' }, { id: 'egress', size: 'large', option: '7d' }])
  expect(toSaved(chooseOption(list, 'egress:2', '30d'))).toEqual([{ id: 'egress', size: 'large' }, { id: 'egress', size: 'large', option: '30d' }])
})
