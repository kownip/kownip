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

  it('turns override blocks into emphasis and drops the rest', () => {
    const t = parse(doc([line('0:00:00.00', '0:00:02.00', '{\\an2\\pos(10,20)\\c&HFF&}plain {\\i1}slanted{\\i0} and {\\b1}bold{\\r} done')]))
    expect(t.cues[0]!.text).toBe('plain <i>slanted</i> and <b>bold</b> done')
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
  it('ends a cue at its end time', () => {
    expect(activeAt(t, 4).bottom).toBe('long\nshort')
    expect(activeAt(t, 5).bottom).toBe('long')
  })
})
