import type { ComponentType, ReactElement } from 'react'
import { afterEach, describe, expect, test } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import * as icons from './index'

afterEach(cleanup)

const exported = icons as unknown as Record<string, unknown>

/** The exported component of that name; the assertion turns a missing or wrong export into a clear failure. */
function glyph(name: string): ComponentType {
  const value = exported[name]
  expect(value, `${name} is not an exported component`).toBeTypeOf('function')
  return value as ComponentType
}


/** The two frames are not glyphs themselves; the exception list is deliberately short and explicit. */
const FRAMES = new Set(['Icon', 'Shape'])
const SHAPES = new Set(['StateCanceledIcon', 'StateCheckIcon', 'StateDotIcon', 'StateRingIcon', 'StateRunningIcon', 'StateTriangleIcon'])
const SPECIAL = new Set(['BrandMark', 'NavIcon', 'KownipLogo', 'KownipWordmark', 'KownipMark', 'KownipName', 'ErrorIcon', 'CheckboxMarkIcon'])

const STROKE_ICONS = Object.entries(exported)
  .filter(([name, value]) => typeof value === 'function' && !FRAMES.has(name) && !SHAPES.has(name) && !SPECIAL.has(name))
  .map(([name]) => name)

function draw(node: ReactElement): SVGSVGElement {
  const { container } = render(node)
  const svg = container.querySelector('svg')
  expect(svg).not.toBeNull()
  return svg as SVGSVGElement
}

describe('the glyphs', () => {
  test('every stroke icon is an aria-hidden svg in the 20px frame that draws something', () => {
    expect(STROKE_ICONS.length).toBeGreaterThan(20)
    for (const name of STROKE_ICONS) {
      const Glyph = glyph(name)
      const svg = draw(<Glyph />)
      expect(svg).toHaveAttribute('aria-hidden', 'true')
      expect(svg).toHaveAttribute('viewBox', '0 0 20 20')
      expect(svg).toHaveAttribute('fill', 'none')
      expect(svg).toHaveAttribute('stroke', 'currentColor')
      expect(svg).toHaveAttribute('stroke-width', '1.5')
      expect(svg).toHaveAttribute('stroke-linecap', 'round')
      expect(svg).toHaveAttribute('stroke-linejoin', 'round')
      expect(svg.children.length, `${name} draws nothing`).toBeGreaterThan(0)
    }
  })
})

describe('the solid glyphs', () => {
  /** Play is the one glyph a filled button draws solid, so the button's ink fills it instead of every icon it holds. */
  test('PlayIcon fills only with filled, and is a line glyph otherwise', () => {
    const PlayIcon = glyph('PlayIcon') as ComponentType<{ filled?: boolean }>
    for (const [filled, fill, stroke] of [[false, 'none', 'currentColor'], [true, 'currentColor', 'none']] as const) {
      const svg = draw(filled ? <PlayIcon filled /> : <PlayIcon />)
      expect(svg).toHaveAttribute('fill', fill)
      expect(svg).toHaveAttribute('stroke', stroke)
    }
  })
})

describe('the brand marks', () => {
  /** A brand mark is the one filled glyph family: the 24px box Simple Icons draws in, filled with the text colour. */
  test('every brand mark is an aria-hidden svg in the 24px box, filled with the text colour, that draws a path', () => {
    const BrandMark = glyph('BrandMark') as ComponentType<{ brand: icons.BrandId }>
    expect(icons.BRAND_IDS.length).toBeGreaterThan(5)
    for (const brand of icons.BRAND_IDS) {
      const svg = draw(<BrandMark brand={brand} />)
      expect(svg).toHaveAttribute('data-brand', brand)
      expect(svg).toHaveAttribute('aria-hidden', 'true')
      expect(svg).toHaveAttribute('viewBox', '0 0 24 24')
      expect(svg).toHaveAttribute('fill', 'currentColor')
      expect(svg.getAttribute('stroke'), `${brand} has a stroke`).toBeNull()
      expect(svg.querySelector('path')?.getAttribute('d'), `${brand} draws nothing`).toBeTruthy()
      cleanup()
    }
  })
})
