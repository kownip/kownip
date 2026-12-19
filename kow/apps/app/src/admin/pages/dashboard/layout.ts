/* The layout of the Dashboard: an ordered list of widgets and sizes, nothing more. The grid packs it (Dashboard.css,
   `grid-auto-flow: dense`), so one layout fits every width. Everything here is a pure function on that list. */
import { MAX_WIDGETS, type SavedWidget } from '../../../portalPrefs'
import { isSize, isWidgetId, widgetDef, type FigureId, type WidgetId, type WidgetSize } from './catalog'

const small = (...ids: FigureId[]): SavedWidget[] => ids.map((id) => ({ id, size: 'small' }))

/** What a person sees who never changed the Dashboard: what happens now, what the server holds, how it is (a row of four
    each on a desktop, and pairs that belong together on a phone), then the lists and charts. */
export const DEFAULT_LAYOUT: readonly SavedWidget[] = [
  ...small('streams', 'egress-now', 'people', 'problems'),
  ...small('movies', 'shows', 'storage', 'disk'),
  ...small('uptime', 'database', 'providers', 'version'),
  { id: 'now-playing', size: 'wide' },
  { id: 'playback', size: 'large' },
  { id: 'egress', size: 'large' },
  { id: 'top-titles', size: 'large' },
  { id: 'top-people', size: 'large' },
  { id: 'libraries', size: 'large' },
  { id: 'users', size: 'large' },
  { id: 'recent', size: 'wide' },
]

/** A widget in a list that is on screen. `key` tells two of the same kind apart; it is not saved. */
export interface Placed extends SavedWidget { key: string }
/** One that this version can draw. */
export interface Shown { key: string; id: WidgetId; size: WidgetSize; option: string | undefined }

/** The figures of a widget that was a group of them before each figure was a widget. */
const GROUPS_BEFORE: Record<string, readonly SavedWidget[]> = {
  glance: small('streams', 'egress-now', 'people', 'movies', 'shows', 'storage'),
  health: small('version', 'uptime', 'database', 'providers', 'disk', 'problems'),
}
/** The figure that says the same as the Small form that a widget had before. */
const SMALL_BEFORE: Record<string, FigureId> = { health: 'problems', 'now-playing': 'streams', egress: 'egress-now', libraries: 'storage' }

/** A saved layout in the widgets of today: an old group becomes its figures, in its place. A figure that is in the list
    already is not added again. Over the limit the figures are left out, never a widget the person chose. */
function inFigures(saved: readonly SavedWidget[]): SavedWidget[] {
  const seen = new Set(saved.map((w) => w.id))
  const isOld = (w: SavedWidget) => Object.hasOwn(GROUPS_BEFORE, w.id)
  let room = MAX_WIDGETS - saved.filter((w) => !isOld(w)).length
  return saved.flatMap((w) => {
    const one = w.size === 'small' && Object.hasOwn(SMALL_BEFORE, w.id) ? SMALL_BEFORE[w.id] : undefined
    if (!isOld(w)) {
      if (one === undefined || seen.has(one)) return [w]
      seen.add(one)
      return small(one)
    }
    const figures = (one ? small(one) : GROUPS_BEFORE[w.id]!).filter((f) => !seen.has(f.id)).slice(0, Math.max(0, room))
    figures.forEach((f) => seen.add(f.id))
    room -= figures.length
    return figures
  })
}

/** The layout to show: the saved one or the first one, with the cards this browser pinned before the Dashboard had
    widgets. What it changes in an old layout becomes the layout at its first save (`useLayout`), which also clears the
    old pins: a widget that the person removes after that does not come back. */
export function layoutOf(saved: readonly SavedWidget[] | null, oldPins: readonly WidgetId[]): SavedWidget[] {
  const list = saved ? inFigures(saved) : [...DEFAULT_LAYOUT]
  const extra = oldPins.filter((id) => !list.some((w) => w.id === id))
  return [...list, ...extra.map((id) => ({ id, size: widgetDef(id).start }))].slice(0, MAX_WIDGETS)
}

/** The list with a key for each widget: its id, and a number from the second of a kind on. */
export function withKeys(list: readonly SavedWidget[]): Placed[] {
  const seen = new Map<string, number>()
  return list.map((w) => {
    const n = (seen.get(w.id) ?? 0) + 1
    seen.set(w.id, n)
    return { ...w, key: n === 1 ? w.id : `${w.id}:${n}` }
  })
}

/** The list as it is saved. */
export const toSaved = (list: readonly Placed[]): SavedWidget[] =>
  list.map(({ id, size, option }) => (option === undefined ? { id, size } : { id, size, option }))

/** Whether two lists save as the same layout. */
export const sameLayout = (a: readonly Placed[], b: readonly Placed[]): boolean => JSON.stringify(toSaved(a)) === JSON.stringify(toSaved(b))

/** The widget to draw, or undefined for one this version does not know or that this server has no use for now. It stays in
    the list. A size that the widget does not have (any more) reads as the nearest one it has, an option as its first one. */
export function shownOf(w: Placed, acquisition: boolean): Shown | undefined {
  if (!isWidgetId(w.id)) return undefined
  const def = widgetDef(w.id)
  if (def.acquisition && !acquisition) return undefined
  const size = def.sizes.find((s) => s === w.size) ?? (isSize(w.size) ? nearestSize(w.id, w.size) : def.start)
  const option = def.choice && (w.option !== undefined && def.choice.options.includes(w.option) ? w.option : def.choice.initial)
  return { key: w.key, id: w.id, size, option }
}

/** The size the widget has that is most like `size`, compared on the grid of a desktop. */
function nearestSize(id: WidgetId, size: WidgetSize): WidgetSize {
  return snapSize(id, 4, spanOf({ id, size }, 4), widgetDef(id).start)
}

export const shownList = (list: readonly Placed[], acquisition: boolean): Shown[] =>
  list.flatMap((w) => shownOf(w, acquisition) ?? [])

/** Whether the gallery offers the widget: it is not on the page yet, or it has a choice that makes two of them differ. */
export const canAdd = (list: readonly SavedWidget[], id: WidgetId): boolean =>
  list.length < MAX_WIDGETS && (widgetDef(id).choice !== undefined || !list.some((w) => w.id === id))

/** Adds a widget at the end. A second one of a kind starts with the first option that no other one shows. */
export function addWidget(list: readonly Placed[], id: WidgetId, size: WidgetSize): Placed[] {
  if (!canAdd(list, id)) return [...list]
  const { choice } = widgetDef(id)
  const same = list.filter((w) => w.id === id)
  const used = same.map((w) => w.option ?? choice?.initial)
  const option = same.length > 0 ? choice?.options.find((o) => !used.includes(o)) : undefined
  const keys = new Set(list.map((w) => w.key))
  let key: string = id
  for (let n = 2; keys.has(key); n++) key = `${id}:${n}`
  return [...list, { key, id, size, ...(option !== undefined && { option }) }]
}

export const removeWidget = (list: readonly Placed[], key: string): Placed[] => list.filter((w) => w.key !== key)
export const resizeWidget = (list: readonly Placed[], key: string, size: WidgetSize): Placed[] =>
  list.map((w) => (w.key === key ? { ...w, size } : w))
export const chooseOption = (list: readonly Placed[], key: string, option: string): Placed[] =>
  list.map((w) => (w.key === key ? { ...w, option } : w))

/** Puts the keys in `order` in the order given. A widget that is not in `order` (one that is not shown) keeps its place. */
export function reorder(list: readonly Placed[], order: readonly string[]): Placed[] {
  const byKey = new Map(list.map((w) => [w.key, w]))
  const next = order.flatMap((key) => byKey.get(key) ?? [])
  const moving = new Set(next.map((w) => w.key))
  let at = 0
  return list.map((w) => (moving.has(w.key) ? next[at++]! : w))
}

/** `keys` with `key` at place `to` (from 0). A place past either end is the end. */
export function moveKey(keys: readonly string[], key: string, to: number): string[] {
  const rest = keys.filter((k) => k !== key)
  if (rest.length === keys.length) return [...keys]
  const at = Math.max(0, Math.min(rest.length, to))
  return [...rest.slice(0, at), key, ...rest.slice(at)]
}

/** How many columns and rows a widget takes on a grid of `columns`. On a phone (two columns) a Wide one is as broad as a
    Large one, and gets the rows it needs instead; an Extra large one is as broad as the page, so the same as Large. Dashboard.css says the same in CSS. */
export function spanOf({ id, size }: Pick<Shown, 'id' | 'size'>, columns: number): Span {
  switch (size) {
    case 'small': return { w: 1, h: 1 }
    case 'medium': return { w: 2, h: 1 }
    case 'tall': return { w: 1, h: 2 }
    case 'large': return { w: 2, h: 2 }
    case 'extra-large': return { w: Math.min(3, columns), h: 2 }
    case 'wide': {
      const { wideRows = 1, narrowRows = wideRows + 1 } = widgetDef(id)
      return { w: columns, h: columns > 2 ? wideRows : narrowRows }
    }
  }
}

/** The grid on a page of `width` px, as Dashboard.css lays it out: its columns, the width of one, and the gap. */
export function gridAt(width: number): { columns: number; cell: number; gap: number } {
  const columns = width >= 1400 ? 6 : width >= 720 ? 4 : 2
  const gap = width >= 720 ? 16 : 14
  return { columns, gap, cell: (width - (columns - 1) * gap) / columns }
}

/** The size of a cell in px, on a grid of `gridAt` with rows `row` px high. */
export function cellSizeOf(w: Pick<Shown, 'id' | 'size'>, { columns, cell, gap }: ReturnType<typeof gridAt>, row: number): { width: number; height: number } {
  const span = spanOf(w, columns)
  return { width: span.w * cell + (span.w - 1) * gap, height: span.h * row + (span.h - 1) * gap }
}

/** The sizes of a widget that differ on a grid of `columns`: on a phone 3 by 2 is the same as 2 by 2. `now` stays. */
export function sizesOn(id: WidgetId, columns: number, now?: WidgetSize): WidgetSize[] {
  const seen = new Map<string, WidgetSize>()
  for (const size of widgetDef(id).sizes) {
    const { w, h } = spanOf({ id, size }, columns)
    const cells = `${w}x${h}`
    if (!seen.has(cells) || size === now) seen.set(cells, size)
  }
  return [...seen.values()]
}

export interface Span { w: number; h: number }
export interface Cell extends Span { x: number; y: number }

/** Where CSS puts each item on a dense grid: the first place, row by row, where it fits. A small item fills a hole that a
    larger one left. The drag asks this for the place that a drop would give. */
export function pack(items: readonly Span[], columns: number): Cell[] {
  const taken: boolean[][] = []
  const free = (x: number, y: number, { w, h }: Span) => {
    for (let row = y; row < y + h; row++) for (let col = x; col < x + w; col++) if (taken[row]?.[col]) return false
    return true
  }
  return items.map((item) => {
    const span = { w: Math.min(item.w, columns), h: item.h }
    for (let y = 0; ; y++) {
      for (let x = 0; x + span.w <= columns; x++) {
        if (!free(x, y, span)) continue
        for (let row = y; row < y + span.h; row++) for (let col = x; col < x + span.w; col++) (taken[row] ??= [])[col] = true
        return { x, y, ...span }
      }
    }
  })
}

/** The cell of each widget when `order` is packed. */
export function arrange(order: readonly string[], spans: ReadonlyMap<string, Span>, columns: number): Map<string, Cell> {
  const cells = pack(order.map((key) => spans.get(key)!), columns)
  return new Map(order.map((key, i) => [key, cells[i]!]))
}

/** The order in which the cells are read: row by row. */
const byReading = (order: readonly string[], cells: ReadonlyMap<string, Cell>) =>
  [...order].sort((a, b) => cells.get(a)!.y - cells.get(b)!.y || cells.get(a)!.x - cells.get(b)!.x)

const overlap = (a: Cell, b: Cell) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
const sameCells = (a: ReadonlyMap<string, Cell>, b: ReadonlyMap<string, Cell>) => [...a].every(([key, c]) => c.x === b.get(key)?.x && c.y === b.get(key)?.y)

/** What a widget away from the held place by one cell costs, against one widget pushed aside (1, and more the farther it
    goes). High enough that a widget lands where it is held, low enough that it does not turn the page over for half a cell. */
const MISS = 8
/** What the order on screen is ahead of the others, so a pointer that rests on a border does not make it flicker. */
const STAY = 0.8

/** The order for a widget held over the grid: it lands as near as it can to where it is held, and pushes as few others as
    it can, each as short a way as it can. `order` is the list as it was when the widget was taken, so the answer does not
    depend on the way the pointer came; `now` is the order on screen.

    The list is packed densely, so moving one widget in it can send another one, far away, up into a hole. Therefore more
    orders than "the same list with one moved" are tried: the widget in each place of the list, changed with each other
    widget, and the pages that keep every other widget where it is, or packed around the held place, read row by row. */
export function makeRoom(order: readonly string[], spans: ReadonlyMap<string, Span>, columns: number, key: string, span: Span, held: { x: number; y: number }, now: readonly string[]): string[] {
  const home = arrange(order, spans, columns)
  const after = new Map(spans).set(key, span)
  // A list in reading order has no widget that stands far from its place in the list.
  const read = byReading(order, home)
  const list = sameCells(home, arrange(read, spans, columns)) ? read : [...order]
  const rest = list.filter((k) => k !== key)

  const w = Math.min(span.w, columns)
  const place: Cell = { x: Math.max(0, Math.min(columns - w, Math.round(held.x - w / 2))), y: Math.max(0, Math.round(held.y - span.h / 2)), w, h: span.h }
  const tries: string[][] = [[...order], [...now], ...Array.from({ length: rest.length + 1 }, (_, at) => moveKey(list, key, at))]
  for (const other of rest) tries.push(list.map((k) => (k === key ? other : k === other ? key : k)))
  tries.push(byReading(list, around(place, key, rest, home, columns, true)), byReading(list, around(place, key, rest, home, columns, false)))

  let best = tries[0]!
  let least = Infinity
  const shown = now.join()
  for (const one of tries) {
    const cells = arrange(one, after, columns)
    const cell = cells.get(key)!
    let cost = MISS * Math.hypot(cell.x + cell.w / 2 - held.x, cell.y + cell.h / 2 - held.y) - (one.join() === shown ? STAY : 0)
    for (const k of rest) {
      const a = home.get(k)!
      const b = cells.get(k)!
      if (a.x !== b.x || a.y !== b.y) cost += 1 + ((a.x - b.x) ** 2 + (a.y - b.y) ** 2) / 4
    }
    if (cost < least - 1e-6) {
      least = cost
      best = one
    }
  }
  // The page as it was keeps its list, and so its look on the other widths.
  return sameCells(arrange(best, after, columns), arrange(order, after, columns)) ? [...order] : best
}

/** The cells with the held widget fixed in `place`. With `keep` every other widget that is not under it stays, and the ones
    under it take the nearest free place; without it they are all packed around it. */
function around(place: Cell, key: string, rest: readonly string[], home: ReadonlyMap<string, Cell>, columns: number, keep: boolean): Map<string, Cell> {
  const cells = new Map([[key, place]])
  const free = (c: Cell) => [...cells.values()].every((other) => !overlap(c, other))
  if (keep) for (const k of rest) if (!overlap(home.get(k)!, place)) cells.set(k, home.get(k)!)
  const rows = Math.max(place.y + place.h, ...[...home.values()].map((c) => c.y + c.h))
  for (const k of rest) {
    if (cells.has(k)) continue
    const from = home.get(k)!
    let best: Cell | undefined
    let nearest = Infinity
    for (let y = 0; y <= rows + place.h; y++) {
      for (let x = 0; x + from.w <= columns; x++) {
        const distance = keep ? Math.hypot(x - from.x, y - from.y) : y * columns + x
        const c = { ...from, x, y }
        if (distance < nearest && free(c)) {
          nearest = distance
          best = c
        }
      }
    }
    cells.set(k, best ?? { ...from, y: rows + place.h + from.y })
  }
  return cells
}

/** The size, of the ones the widget has, that is nearest to `want` (cells, not whole). `now` wins a near tie, and where two
    sizes look the same on this grid (3 by 2 on two columns). */
export function snapSize(id: WidgetId, columns: number, want: Span, now: WidgetSize): WidgetSize {
  let best = now
  let least = Infinity
  for (const size of widgetDef(id).sizes) {
    const span = spanOf({ id, size }, columns)
    const distance = Math.hypot(span.w - want.w, span.h - want.h) - (size === now ? 0.15 : 0)
    if (distance < least - 1e-6) {
      least = distance
      best = size
    }
  }
  return best
}
