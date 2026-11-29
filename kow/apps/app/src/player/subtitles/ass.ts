/** Reads an ASS or SSA document into plain cues, for drawing in the viewer's own subtitle style. Everything that makes a file
    look like itself (fonts, colours, positions, effects) is dropped on purpose: a viewer who picked "Your style" wants their
    look, and a file that must look like itself goes to libass instead. What stays is the words, the timing, italic, bold and
    underline, line breaks, and whether the line sits at the top or the bottom. */

export interface AssCue {
  /** Seconds. */
  start: number
  end: number
  /** The words with `<i> <b> <u>` for the three kinds of emphasis and `\n` between lines. */
  text: string
  /** Sits against the top of the picture (`\an7` to `\an9`) rather than the bottom. */
  top: boolean
}

export interface AssTrack {
  /** Sorted by start. */
  cues: AssCue[]
  /** The longest cue, so a lookup knows how far back to scan. */
  longest: number
}

/** `H:MM:SS.cc`, with the fraction of any length. */
function seconds(stamp: string): number | undefined {
  const m = /^(\d+):(\d{1,2}):(\d{1,2})(?:[.:](\d+))?$/.exec(stamp.trim())
  if (!m) return undefined
  return Number(m[1]) * 3600 + Number(m[2]) * 60 + Number(m[3]) + (m[4] ? Number('0.' + m[4]) : 0)
}

/** A style's alignment as the numpad digit (1 to 9). SSA's own numbering (1-3 bottom, 5-7 top, 9-11 middle) is translated. */
function numpad(value: number, legacy: boolean): number {
  if (!legacy) return value
  if (value > 8) return 5
  if (value > 4) return 8
  return 2
}

/** The columns of a `Format:` line, lower-cased. */
const columns = (line: string) => line.slice(line.indexOf(':') + 1).split(',').map((c) => c.trim().toLowerCase())

/** Splits a row into `count` fields; the last one keeps its commas (the text of a dialogue line has them). */
function fields(rest: string, count: number): string[] {
  const out: string[] = []
  let from = 0
  for (let i = 0; i < count - 1; i++) {
    const at = rest.indexOf(',', from)
    if (at < 0) break
    out.push(rest.slice(from, at).trim())
    from = at + 1
  }
  out.push(rest.slice(from))
  return out
}

/** One event's text: the override blocks (`{\i1}`) become emphasis tags or are dropped. `null` when the event is not words
    (a drawing, an effect that moves) and so has nothing to show in a plain style. */
function words(raw: string): { text: string; top?: boolean } | null {
  let italic = false, bold = false, underline = false, drawing = false
  let top: boolean | undefined
  let out = ''
  const wrap = (s: string) => {
    if (!s) return ''
    let r = s
    if (underline) r = `<u>${r}</u>`
    if (bold) r = `<b>${r}</b>`
    if (italic) r = `<i>${r}</i>`
    return r
  }
  let at = 0
  for (const block of raw.matchAll(/\{([^}]*)\}/g)) {
    const text = raw.slice(at, block.index)
    if (!drawing) out += wrap(text.replace(/\\N/g, '\n').replace(/\\n/g, ' ').replace(/\\h/g, ' '))
    at = (block.index ?? 0) + block[0].length
    // Moving text is an effect (a credit roll, a sign sliding in), not a line to read.
    if (/\\move\(/.test(block[1]!)) return null
    // Tags inside a transform (`\t(...)`) are the animation's, not the line's.
    const tags = block[1]!.replace(/\\t\([^)]*\)/g, '')
    for (const t of tags.matchAll(/\\(an[1-9]|[ibu]\d+|p\d+|r)/g)) {
      const tag = t[1]!
      if (tag === 'r') { italic = bold = underline = false; continue }
      if (tag.startsWith('an')) { top = Number(tag[2]) >= 7; continue }
      const n = Number(tag.slice(1))
      if (tag[0] === 'i') italic = n === 1
      else if (tag[0] === 'b') bold = n === 1 || n >= 600
      else if (tag[0] === 'u') underline = n === 1
      else if (tag[0] === 'p') drawing = n > 0
    }
  }
  if (!drawing) out += wrap(raw.slice(at).replace(/\\N/g, '\n').replace(/\\n/g, ' ').replace(/\\h/g, ' '))
  const text = out.replace(/^\n+|\n+$/g, '')
  return text.replace(/<\/?[ibu]>|\s/g, '') ? { text, top } : null
}

/** What a script's header says about its events: the column order of a `Dialogue:` line and each style's alignment. */
export interface AssHeader {
  /** Style name to numpad alignment (1 to 9). */
  styles: Map<string, number>
  /** The columns of the `[Events]` `Format:` line, lower-cased. Empty when the header has none. */
  eventCols: string[]
}

const lines = (doc: string) => doc.split(/\r\n|\r|\n/)

/** Reads the styles and the events `Format:` line of a script. Any `Dialogue:` lines in it are ignored. */
export function parseAssHeader(doc: string): AssHeader {
  const styles = new Map<string, number>()
  let section = ''
  let styleCols: string[] = []
  let eventCols: string[] = []
  for (const line of lines(doc)) {
    const head = /^\s*\[([^\]]+)\]\s*$/.exec(line)
    if (head) { section = head[1]!.toLowerCase(); continue }
    if (section === 'v4+ styles' || section === 'v4 styles') {
      if (/^format:/i.test(line)) styleCols = columns(line)
      else if (/^style:/i.test(line) && styleCols.length) {
        const f = fields(line.slice(line.indexOf(':') + 1), styleCols.length)
        const name = f[styleCols.indexOf('name')]
        const align = Number(f[styleCols.indexOf('alignment')])
        if (name && Number.isFinite(align)) styles.set(name, numpad(align, section === 'v4 styles'))
      }
    } else if (section === 'events' && /^format:/i.test(line)) eventCols = columns(line)
  }
  return { styles, eventCols }
}

/** The `Dialogue:` lines of a text, as they are (a subtitle segment is only these lines). */
export function dialogueLines(text: string): string[] {
  return lines(text).filter((line) => /^dialogue:/i.test(line))
}

/** The cues of `Dialogue:` lines, read with the header's columns and styles, sorted by start. Lines that show no words are
    left out. */
export function parseDialogue(header: AssHeader, dialogue: string[]): AssCue[] {
  const { styles, eventCols } = header
  const cues: AssCue[] = []
  if (!eventCols.length) return cues
  for (const line of dialogue) {
    const f = fields(line.slice(line.indexOf(':') + 1), eventCols.length)
    const start = seconds(f[eventCols.indexOf('start')] ?? '')
    const end = seconds(f[eventCols.indexOf('end')] ?? '')
    if (start === undefined || end === undefined || end <= start) continue
    if (/^(scroll|banner)/i.test(f[eventCols.indexOf('effect')] ?? '')) continue
    const w = words(f[eventCols.indexOf('text')] ?? '')
    if (!w) continue
    const align = styles.get(f[eventCols.indexOf('style')] ?? '') ?? 2
    cues.push({ start, end, text: w.text, top: w.top ?? align >= 7 })
  }
  return cues.sort((a, b) => a.start - b.start)
}

/** A track with no cues. */
export const NO_CUES: AssTrack = { cues: [], longest: 0 }

/** A new track with `cues` added: the list stays sorted by start and `longest` stays true. `track` is not changed. */
export function addCues(track: AssTrack, cues: AssCue[]): AssTrack {
  if (!cues.length) return track
  const all = track.cues.concat(cues).sort((a, b) => a.start - b.start)
  return { cues: all, longest: cues.reduce((m, c) => Math.max(m, c.end - c.start), track.longest) }
}

/** A whole script: its header and the `Dialogue:` lines of its `[Events]` section. */
export function parseAss(doc: string): AssTrack {
  let section = ''
  const dialogue: string[] = []
  for (const line of lines(doc)) {
    const head = /^\s*\[([^\]]+)\]\s*$/.exec(line)
    if (head) section = head[1]!.toLowerCase()
    else if (section === 'events' && /^dialogue:/i.test(line)) dialogue.push(line)
  }
  return addCues(NO_CUES, parseDialogue(parseAssHeader(doc), dialogue))
}

/** What is on screen at `time`: the words of every cue showing, joined by line breaks, once each (typeset files repeat a
    line on several layers), top and bottom apart. */
export function activeAt(track: AssTrack, time: number): { bottom: string; top: string } {
  const { cues, longest } = track
  // The last cue that has started, then back as far as the longest cue could still be running.
  let lo = 0, hi = cues.length
  while (lo < hi) { const mid = (lo + hi) >> 1; if (cues[mid]!.start <= time) lo = mid + 1; else hi = mid }
  const bottom: string[] = [], top: string[] = []
  for (let i = lo - 1; i >= 0 && cues[i]!.start >= time - longest; i--) {
    const c = cues[i]!
    if (c.end <= time) continue
    const list = c.top ? top : bottom
    if (!list.includes(c.text)) list.unshift(c.text)
  }
  return { bottom: bottom.join('\n'), top: top.join('\n') }
}
