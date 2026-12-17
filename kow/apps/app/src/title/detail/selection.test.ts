import { describe, expect, it } from 'vitest'
import { clickKind, extendMarks } from './selection'

const order = ['a', 'b', 'c', 'd', 'e']

describe('extendMarks', () => {
  it('marks the range from the open episode on the first shift click', () => {
    const r = extendMarks(order, new Set(), undefined, 'b', 'd', 'range')
    expect([...r.keys]).toEqual(['b', 'c', 'd'])
    expect(r.anchor).toBe('b')
  })
  it('marks a range upwards and keeps earlier marks', () => {
    const r = extendMarks(order, new Set(['a']), 'e', undefined, 'c', 'range')
    expect([...r.keys].sort()).toEqual(['a', 'c', 'd', 'e'])
  })
  it('marks only the clicked episode when nothing gives a start', () => {
    expect([...extendMarks(order, new Set(), undefined, undefined, 'c', 'range').keys]).toEqual(['c'])
  })
  it('takes the open episode with the first cmd click', () => {
    expect([...extendMarks(order, new Set(), undefined, 'a', 'c', 'toggle').keys]).toEqual(['a', 'c'])
  })
  it('flips a mark and moves the anchor', () => {
    const on = extendMarks(order, new Set(['a']), 'a', undefined, 'c', 'toggle')
    expect([...on.keys]).toEqual(['a', 'c'])
    const off = extendMarks(order, on.keys, on.anchor, undefined, 'c', 'toggle')
    expect([...off.keys]).toEqual(['a'])
    expect(off.anchor).toBe('c')
  })
})

describe('clickKind', () => {
  it('reads the modifiers', () => {
    expect(clickKind({ shiftKey: true, metaKey: false, ctrlKey: false })).toBe('range')
    expect(clickKind({ shiftKey: false, metaKey: true, ctrlKey: false })).toBe('toggle')
    expect(clickKind({ shiftKey: false, metaKey: false, ctrlKey: true })).toBe('toggle')
    expect(clickKind({ shiftKey: false, metaKey: false, ctrlKey: false })).toBe('plain')
  })
})
