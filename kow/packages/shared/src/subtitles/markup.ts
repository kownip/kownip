export type CueTag = 'i' | 'b' | 'u'
export type CueNode = string | { tag: CueTag; children: CueNode[] }

const TAG = /<(\/?)([ibu])>/gi

/**
 * Parse the few tags a cue may carry (`<i> <b> <u>`) into a tree. Everything else, including any
 * other markup, stays literal text: nothing here is ever treated as HTML. Stray closers are ignored
 * and tags left open are closed at the end of the line.
 */
export function parseCue(line: string): CueNode[] {
  const root: CueNode[] = []
  const stack: Array<{ tag: CueTag; children: CueNode[] }> = []
  const target = () => (stack.length ? stack[stack.length - 1]!.children : root)
  let last = 0
  for (const m of line.matchAll(TAG)) {
    const at0 = m.index ?? 0
    if (at0 > last) target().push(line.slice(last, at0))
    last = at0 + m[0].length
    const tag = (m[2] ?? 'i').toLowerCase() as CueTag
    if (!m[1]) {
      const node = { tag, children: [] as CueNode[] }
      target().push(node)
      stack.push(node)
    } else {
      const at = stack.map((s) => s.tag).lastIndexOf(tag)
      if (at >= 0) stack.length = at
    }
  }
  if (last < line.length) target().push(line.slice(last))
  return root
}

/** Split a cue into lines on any newline form. */
export const cueLines = (text: string): string[] => text.split(/\r\n|\r|\n/)
