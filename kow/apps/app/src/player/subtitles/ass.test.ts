import { describe, expect, it } from 'vitest'
import { activeAt, addCues, dialogueLines, NO_CUES, parseAssHeader, parseDialogue } from './ass'

const doc = (events: string[], align = 2) => `[Script Info]
Title: test

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, Bold, Italic, Alignment
Style: Default,Arial,20,&H00FFFFFF,0,0,${align}
Style: Top,Arial,20,&H00FFFFFF,0,0,8

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
${events.join('\n')}
`

const parse = (text: string) => addCues(NO_CUES, parseDialogue(parseAssHeader(text), dialogueLines(text)))

const line = (start: string, end: string, text: string, style = 'Default', effect = '') =>
  `Dialogue: 0,${start},${end},${style},,0,0,0,${effect},${text}`

describe('parseDialogue', () => {
  it('reads timing and keeps the commas of the text', () => {
    const t = parse(doc([line('0:00:01.50', '0:00:03.00', 'Well, well, well')]))
    expect(t.cues).toEqual([{ start: 1.5, end: 3, text: 'Well, well, well', top: false }])
  })

  it('turns override blocks into emphasis and drops the rest', () => {
    const t = parse(doc([line('0:00:00.00', '0:00:02.00', '{\\an2\\pos(10,20)\\c&HFF&}plain {\\i1}slanted{\\i0} and {\\b1}bold{\\r} done')]))
    expect(t.cues[0]!.text).toBe('plain <i>slanted</i> and <b>bold</b> done')
  })

  it('handles line breaks and hard spaces', () => {
    const t = parse(doc([line('0:00:00.00', '0:00:02.00', 'one\\Ntwo\\hthree')]))
    expect(t.cues[0]!.text).toBe('one\ntwo three')
  })

  it('puts a line at the top from its style or its \\an tag', () => {
    const t = parse(doc([
      line('0:00:00.00', '0:00:01.00', 'style', 'Top'),
      line('0:00:02.00', '0:00:03.00', '{\\an8}tag'),
      line('0:00:04.00', '0:00:05.00', '{\\an2}bottom', 'Top'),
    ]))
    expect(t.cues.map((c) => c.top)).toEqual([true, true, false])
  })

  it('skips drawings, moving text, scrolls and empty lines', () => {
    const t = parse(doc([
      line('0:00:00.00', '0:00:01.00', '{\\p1}m 0 0 l 10 0 10 10{\\p0}'),
      line('0:00:00.00', '0:00:01.00', '{\\move(0,0,100,0)}sliding'),
      line('0:00:00.00', '0:00:01.00', 'roll', 'Default', 'Scroll up;0;100;50'),
      line('0:00:00.00', '0:00:01.00', '{\\i1}{\\i0}'),
      line('0:00:02.00', '0:00:03.00', 'kept'),
    ]))
    expect(t.cues.map((c) => c.text)).toEqual(['kept'])
  })

  it('ignores a transform\'s tags', () => {
    const t = parse(doc([line('0:00:00.00', '0:00:01.00', '{\\t(0,500,\\i1)}still plain')]))
    expect(t.cues[0]!.text).toBe('still plain')
  })

  it('reads a CRLF file and sorts by start', () => {
    const t = parse(doc([line('0:00:05.00', '0:00:06.00', 'b'), line('0:00:01.00', '0:00:02.00', 'a')]).replace(/\n/g, '\r\n'))
    expect(t.cues.map((c) => c.text)).toEqual(['a', 'b'])
  })

  it('translates SSA alignment', () => {
    const ssa = `[V4 Styles]
Format: Name, Alignment
Style: Default,6
[Events]
Format: Marked, Start, End, Style, Text
Dialogue: Marked=0,0:00:00.00,0:00:01.00,Default,up top`
    expect(parse(ssa).cues[0]!.top).toBe(true)
  })

  it('returns no cues for something that is not ASS', () => {
    expect(parse('WEBVTT\n\n00:00.000 --> 00:01.000\nhi').cues).toEqual([])
  })
})

describe('activeAt', () => {
  const t = parse(doc([
    line('0:00:00.00', '0:00:10.00', 'long'),
    line('0:00:02.00', '0:00:04.00', 'short'),
    line('0:00:03.00', '0:00:05.00', 'short'),
    line('0:00:03.00', '0:00:05.00', 'up', 'Top'),
  ]))

  it('joins the cues showing, once each, top and bottom apart', () => {
    expect(activeAt(t, 3.5)).toEqual({ bottom: 'long\nshort', top: 'up' })
  })
  it('finds a long cue under later short ones', () => {
    expect(activeAt(t, 8)).toEqual({ bottom: 'long', top: '' })
  })
  it('is empty before, between and after', () => {
    expect(activeAt(t, 10)).toEqual({ bottom: '', top: '' })
    expect(activeAt(parse(''), 1)).toEqual({ bottom: '', top: '' })
  })
  it('ends a cue at its end time', () => {
    expect(activeAt(t, 4).bottom).toBe('long\nshort')
    expect(activeAt(t, 5).bottom).toBe('long')
  })
})

describe('segments: a header, then Dialogue lines', () => {
  const header = doc([])
  it('reads a segment\'s lines with the header\'s columns and styles', () => {
    const h = parseAssHeader(header)
    const lines = dialogueLines(`${line('0:00:04.00', '0:00:05.00', 'b', 'Top')}\n${line('0:00:01.00', '0:00:02.00', 'a, too')}\n`)
    expect(parseDialogue(h, lines)).toEqual([
      { start: 1, end: 2, text: 'a, too', top: false },
      { start: 4, end: 5, text: 'b', top: true },
    ])
  })
  it('reads no cues without an events format line', () => {
    expect(parseDialogue(parseAssHeader('[Script Info]\n'), [line('0:00:01.00', '0:00:02.00', 'a')])).toEqual([])
  })
  it('adds cues in start order and keeps the longest', () => {
    const h = parseAssHeader(header)
    const one = addCues(NO_CUES, parseDialogue(h, [line('0:00:10.00', '0:00:11.00', 'late')]))
    const two = addCues(one, parseDialogue(h, [line('0:00:01.00', '0:00:09.00', 'early, long')]))
    expect(two.cues.map((c) => c.text)).toEqual(['early, long', 'late'])
    expect(two.longest).toBe(8)
    expect(one.cues).toHaveLength(1)
    expect(activeAt(two, 5).bottom).toBe('early, long')
  })
})
