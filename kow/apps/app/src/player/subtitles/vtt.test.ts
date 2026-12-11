import { describe, expect, it } from 'vitest'
import { parseVtt } from './vtt'

describe('parseVtt', () => {

  it('keeps italic, bold and underline, and drops voices, classes and other tags', () => {
    const [cue] = parseVtt('WEBVTT\n\n00:00.000 --> 00:01.000\n<v Bob>Hi <i.loud>there</i> <c.x>&amp;</c> <b>bold</b> <u>u</u><00:00.500> <ruby>x</ruby>\n')
    expect(cue!.text).toBe('Hi <i>there</i> & <b>bold</b> <u>u</u> x')
  })

  it('reads CRLF, skips a cue with bad timing or no words, and an empty segment has no cues', () => {
    expect(parseVtt('WEBVTT\r\n\r\n00:02.000 --> 00:01.000\r\nbackwards\r\n\r\n00:03.000 --> 00:04.000\r\n<i></i>\r\n\r\n00:05.000 --> 00:06.000\r\nok\r\n').map((c) => c.text)).toEqual(['ok'])
    expect(parseVtt('WEBVTT\n')).toEqual([])
    expect(parseVtt('')).toEqual([])
  })
})
