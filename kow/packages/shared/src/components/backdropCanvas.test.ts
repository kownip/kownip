import { describe, expect, it } from 'vitest'
import { parseColor } from './backdropCanvas'

// The production build minifies rgba() tokens to 8-digit hex. Both forms must give the same colour.
describe('parseColor', () => {
  it('reads rgba() and rgb()', () => {
    expect(parseColor('rgba(110, 170, 70, 0.40)')).toEqual([110, 170, 70, 0.4])
    expect(parseColor(' rgb(0, 0, 0)')).toEqual([0, 0, 0, 1])
    expect(parseColor('rgb(110 170 70 / 40%)')).toEqual([110, 170, 70, 0.4])
  })

  it('reads the minified 8-digit hex of a backdrop token', () => {
    const [r, g, b, a] = parseColor('#6eaa4666')
    expect([r, g, b]).toEqual([110, 170, 70])
    expect(a).toBeCloseTo(0.4, 2)
  })

  it('reads short and 6-digit hex', () => {
    expect(parseColor('#000')).toEqual([0, 0, 0, 1])
    expect(parseColor('#fff8')).toEqual([255, 255, 255, 0x88 / 255])
    expect(parseColor('#1E7D82')).toEqual([30, 125, 130, 1])
  })

  it('reads color(srgb) on a 0-1 scale', () => {
    expect(parseColor('color(srgb 1 0.5 0 / 0.25)')).toEqual([255, 127.5, 0, 0.25])
  })
})
