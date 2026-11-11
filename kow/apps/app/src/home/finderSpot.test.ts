import { describe, expect, it } from 'vitest'
import { fitSpot, getSpot, isMoved, keptResults, resetSpot, setSpot } from './finderSpot'

const view = { width: 1000, height: 800 }
const rect = { left: 190, right: 810, top: 128 } // 620 wide, centred, at the default spot
const home = { x: 0, y: 0 }

describe('fitSpot', () => {
  it('leaves a spot that fits alone', () => {
    expect(fitSpot(rect, home, { x: 100, y: 50 }, view, 14, 200)).toEqual({ x: 100, y: 50 })
  })
  it('stops the panel at the sides, keeping the edge gap', () => {
    expect(fitSpot(rect, home, { x: -500, y: 0 }, view, 14, 200)).toEqual({ x: -176, y: 0 })
    expect(fitSpot(rect, home, { x: 500, y: 0 }, view, 14, 200)).toEqual({ x: 176, y: 0 })
  })
  it('keeps the top on screen, and enough of the panel below it', () => {
    expect(fitSpot(rect, home, { x: 0, y: -500 }, view, 14, 200)).toEqual({ x: 0, y: -114 })
    expect(fitSpot(rect, home, { x: 0, y: 900 }, view, 14, 200)).toEqual({ x: 0, y: 458 })
  })
  it('pulls a panel back in when the window has shrunk', () => {
    expect(fitSpot({ left: 390, right: 1010, top: 128 }, { x: 200, y: 0 }, { x: 200, y: 0 }, { width: 900, height: 800 }, 14, 200)).toEqual({ x: 76, y: 0 })
  })
})

describe('the spot store', () => {
  it('counts only a real move as moved, and reset puts it home', () => {
    expect(isMoved(getSpot())).toBe(false)
    setSpot({ x: 5, y: 0 })
    expect(isMoved(getSpot())).toBe(true)
    setSpot({ x: 0, y: 0 })
    expect(isMoved(getSpot())).toBe(false)
    setSpot({ x: 5, y: 7 })
    resetSpot()
    expect(getSpot()).toEqual({ x: 0, y: 0 })
    expect(isMoved(getSpot())).toBe(false)
  })
})

describe('keptResults', () => {
  it('keeps 4 results in the small size and 3 enlarged, whose posters are bigger, with a heading above', () => {
    expect(keptResults(false)).toBe(36 + 4 * 64 + 3 * 2)
    expect(keptResults(true)).toBe(36 + 3 * 131 + 2 * 2)
  })
  it('goes by what is drawn when that is known', () => {
    expect(keptResults(false, 400)).toBe(400)
    expect(keptResults(true, 214)).toBe(214)
  })
})
