/* The layout of a Dashboard as a text to share. It says which widgets, how large and with which range, in order, and
   nothing about a person, a server or a library. A text from somebody else is not trusted: only names that this version
   knows come out of `readLayoutFile`. */
import { MAX_WIDGETS, type SavedWidget } from '../../../portalPrefs'
import { SIZE_LABEL, isSize, isWidgetId, widgetDef, type WidgetId } from './catalog'
import { canAdd, shownOf, withKeys } from './layout'

/** What the file says it is, as the files of rules do. */
const KIND = 'dashboard-layout'
const VERSION = 1
/** A full layout is about 6 KB. */
export const MAX_LAYOUT_BYTES = 64_000

const NOT_A_LAYOUT = 'This is not a Dashboard layout from kownip.'

/** The text of a layout. It holds only the widgets that this version knows, each with a size it offers. */
export function layoutFile(list: readonly SavedWidget[]): string {
  const widgets = withKeys(list).flatMap((w) => {
    const shown = shownOf(w, true)
    if (!shown) return []
    return [{ id: shown.id, size: shown.size, ...(shown.option !== undefined && w.option === shown.option && { range: shown.option }) }]
  })
  return JSON.stringify({ kownip: KIND, version: VERSION, widgets }, null, 2)
}

export interface LayoutReading {
  widgets: SavedWidget[]
  /** What is different from the text, a sentence each. */
  notes: string[]
}

const record = (value: unknown): Record<string, unknown> | undefined =>
  typeof value === 'object' && value !== null && !Array.isArray(value) ? value as Record<string, unknown> : undefined

const count = (n: number, one: string, many: string) => `${n.toLocaleString()} ${n === 1 ? one : many}`
const names = (ids: ReadonlySet<WidgetId>) => new Intl.ListFormat('en', { type: 'conjunction' }).format([...ids].map((id) => widgetDef(id).name))

/** Reads the text of a layout: its widgets in words of this version, and what was left out or changed. A string is the
    reason why it cannot be used. It repeats nothing from the text. */
export function readLayoutFile(text: string): LayoutReading | string {
  if (text.length > MAX_LAYOUT_BYTES) return NOT_A_LAYOUT
  let file: Record<string, unknown> | undefined
  try {
    file = record(JSON.parse(text))
  } catch {
    return NOT_A_LAYOUT
  }
  if (file?.kownip !== KIND || typeof file.version !== 'number' || !Array.isArray(file.widgets)) return NOT_A_LAYOUT
  if (file.version !== VERSION) return 'This layout is from another version of kownip. This server cannot read it.'

  const widgets: SavedWidget[] = []
  let unknown = 0
  let full = 0
  const twice = new Set<WidgetId>()
  const resized = new Map<WidgetId, string>()
  const ranged = new Set<WidgetId>()
  for (const entry of file.widgets as unknown[]) {
    const { id, size, range } = record(entry) ?? {}
    if (typeof id !== 'string' || !isWidgetId(id) || typeof size !== 'string' || !isSize(size)) {
      unknown++
      continue
    }
    if (widgets.length >= MAX_WIDGETS) {
      full++
      continue
    }
    if (!canAdd(widgets, id)) {
      twice.add(id)
      continue
    }
    const option = typeof range === 'string' ? range : undefined
    const shown = shownOf({ key: id, id, size, option }, true)!
    if (shown.size !== size) resized.set(id, SIZE_LABEL[shown.size])
    const hasRange = option !== undefined && shown.option === option
    if (range !== undefined && !hasRange) ranged.add(id)
    widgets.push({ id, size: shown.size, ...(hasRange && { option }) })
  }
  const notes = [
    unknown > 0 && `${count(unknown, 'widget is', 'widgets are')} left out: this version of kownip does not know ${unknown === 1 ? 'it' : 'them'}.`,
    twice.size > 0 && `Left out the second time: ${names(twice)}.`,
    full > 0 && `${count(full, 'widget is', 'widgets are')} left out: a Dashboard holds ${MAX_WIDGETS}.`,
    ...[...resized].map(([id, size]) => `${widgetDef(id).name} is ${size} here: it does not have the size in the text.`),
    ranged.size > 0 && `With the usual range, because the one in the text does not exist here: ${names(ranged)}.`,
  ].filter((note) => note !== false)
  return { widgets, notes }
}
