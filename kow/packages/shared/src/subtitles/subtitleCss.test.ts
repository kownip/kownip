import { expect, test } from 'vitest'
import { subtitleCss } from './subtitleCss'
import { DEFAULT_SUBTITLE_STYLE as D, resolveStyle } from './style'

const css = (o = {}) => subtitleCss(resolveStyle(D, o)) as Record<string, string>

test('size is a share of the container height', () => {
  expect(css({ size: 7 })['--sub-size']).toBe('7cqh')
})

test('position maps into the safe area from the bottom', () => {
  expect(css({ position: 0 })['--sub-offset']).toBe('5cqh')
  expect(css({ position: 80 })['--sub-offset']).toBe('77cqh')
})

test('background box colour carries the opacity', () => {
  expect(css({ background: { color: '#ff8000', opacity: 0.5 } })['--sub-bg']).toBe('rgba(255, 128, 0, 0.5)')
})

test('edge picks a shadow ring, a drop shadow or neither', () => {
  expect(css({ edge: 'none' })['--sub-shadow']).toBe('none')
  const outline = css({ edge: 'outline' })['--sub-shadow']!
  expect(outline.split('), ').length + outline.split('rgba(').length - 1).toBeGreaterThan(24) // a ring, not one offset
  expect(outline).toContain('0.08em')
  expect(css({ edge: 'shadow' })['--sub-shadow']).not.toBe('none')
  expect(css({ edge: 'raised' })['--sub-shadow']).toContain('rgba(255, 255, 255')
  expect(css({ edge: 'outline-shadow' })['--sub-shadow']).toContain('0.05em 0.05em 0')
})

test('font and colour come from the style', () => {
  const out = css({ font: 'serif', color: '#ffee00' })
  expect(out['--sub-font']).toContain('Lora')
  expect(out['--sub-color']).toBe('#ffee00')
})

test('is pure', () => {
  expect(subtitleCss(D)).toEqual(subtitleCss(D))
})

test('edge size scales the outline and the shadow; edge colour inks them', () => {
  expect(css({ edge: 'outline', edgeSize: 2 })['--sub-shadow']).toContain('0.16em')
  expect(css({ edge: 'outline-shadow', edgeSize: 2 })['--sub-shadow']).toContain('0.1em 0.1em 0')
  expect(css({ edge: 'outline', edgeColor: '#ff0000' })['--sub-shadow']).toContain('rgba(255, 0, 0')
})

test('edge angle turns the shadow around', () => {
  const down = css({ edge: 'shadow', edgeAngle: 90 })['--sub-shadow']!
  expect(down).toContain('0em 0.141em')
  const left = css({ edge: 'shadow', edgeAngle: 180 })['--sub-shadow']!
  expect(left).toContain('-0.141em 0em')
  expect(css({ edge: 'outline', edgeAngle: 180 })['--sub-shadow']).toBe(css({ edge: 'outline' })['--sub-shadow'])
})
