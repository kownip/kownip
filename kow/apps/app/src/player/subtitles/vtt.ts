/** Reads a WebVTT document into plain cues, for drawing in the viewer's own subtitle style. Positions, regions, styles, classes
    and voices are dropped; the words, the timing, italic, bold, underline and line breaks stay. */

import type { AssCue } from './ass'

/** `hh:mm:ss.mmm` or `mm:ss.mmm`, in seconds. */
function seconds(stamp: string): number | undefined {
  const m = /^(?:(\d+):)?(\d{2}):(\d{2})\.(\d{3})$/.exec(stamp)
  if (!m) return undefined
  return Number(m[1] ?? 0) * 3600 + Number(m[2]) * 60 + Number(m[3]) + Number(m[4]) / 1000
}

const ENTITIES: Record<string, string> = { amp: '&', lt: '<', gt: '>', nbsp: '\u00a0', lrm: '\u200e', rlm: '\u200f' }

/** A cue's payload: `<i> <b> <u>` stay (without their classes), every other tag goes (voice, class, ruby, timestamps), and the
    character references become characters. */
function cueText(payload: string): string {
  return payload
    .replace(/<(\/?)([a-z]+)?[^>]*>/gi, (_, close: string, tag: string | undefined) => {
      const name = tag?.toLowerCase()
      return name === 'i' || name === 'b' || name === 'u' ? `<${close}${name}>` : ''
    })
    .replace(/&(amp|lt|gt|nbsp|lrm|rlm);/g, (_, name: string) => ENTITIES[name]!)
}

/** The cues of a WebVTT document, in the order they appear. The `WEBVTT` header (with an `X-TIMESTAMP-MAP` line, which kow
    ignores: cue times are media times), `NOTE`, `STYLE` and `REGION` blocks are skipped, and so are the cue settings after the
    timing. */
export function parseVtt(doc: string): AssCue[] {
  const cues: AssCue[] = []
  for (const block of doc.replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n').split(/\n{2,}/)) {
    const lines = block.split('\n')
    if (/^(WEBVTT|NOTE|STYLE|REGION)(\s|$)/.test(lines[0] ?? '')) continue
    const at = lines.findIndex((line) => line.includes('-->'))
    if (at < 0) continue
    const timing = /^\s*(\S+)\s+-->\s+(\S+)/.exec(lines[at]!)
    const start = timing ? seconds(timing[1]!) : undefined
    const end = timing ? seconds(timing[2]!) : undefined
    if (start === undefined || end === undefined || end <= start) continue
    const text = cueText(lines.slice(at + 1).join('\n')).replace(/^\n+|\n+$/g, '')
    if (text.replace(/<\/?[ibu]>|\s/g, '')) cues.push({ start, end, text, top: false })
  }
  return cues
}
