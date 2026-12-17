/** Which episodes of a season are marked for an action on several at once. The marks belong to one season. */
export interface Marks { season?: number; keys: ReadonlySet<string>; anchor?: string }

export const noMarks: Marks = { keys: new Set() }

/** The keys that stay marked after a click with `shift` or `cmd`/`ctrl` leaves marked. `open` is the episode that is open (it
    counts as the first mark, so the first modifier click grows from it). A shift click marks the range from the anchor
    to `key`, and keeps the other marks; a cmd or ctrl click flips `key`. */
export function extendMarks(order: readonly string[], marks: ReadonlySet<string>, anchor: string | undefined, open: string | undefined, key: string, how: 'range' | 'toggle'): { keys: Set<string>; anchor: string } {
  const keys = new Set(marks)
  const from = anchor ?? open
  if (how === 'toggle') {
    if (!keys.size && open && open !== key) keys.add(open)
    if (!keys.delete(key)) keys.add(key)
    return { keys, anchor: key }
  }
  const a = from === undefined ? -1 : order.indexOf(from)
  const b = order.indexOf(key)
  if (a < 0 || b < 0) { keys.add(key); return { keys, anchor: key } }
  for (const k of order.slice(Math.min(a, b), Math.max(a, b) + 1)) keys.add(k)
  return { keys, anchor: from! }
}

/** What a click does to the marks: a modifier extends them, a plain click leaves nothing marked. */
export const clickKind = (e: { shiftKey: boolean; metaKey: boolean; ctrlKey: boolean }): 'range' | 'toggle' | 'plain' =>
  e.shiftKey ? 'range' : e.metaKey || e.ctrlKey ? 'toggle' : 'plain'
