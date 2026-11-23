import type { ComponentType, ReactElement } from 'react'
import { afterEach, describe, expect, test } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import * as icons from './index'
import type { NavIconName } from './index'

afterEach(cleanup)

const exported = icons as unknown as Record<string, unknown>

/** The exported component of that name; the assertion turns a missing or wrong export into a clear failure. */
function glyph(name: string): ComponentType {
  const value = exported[name]
  expect(value, `${name} is not an exported component`).toBeTypeOf('function')
  return value as ComponentType
}

/** Every file in this folder, so the barrel cannot fall behind it. */
const modules = import.meta.glob('./*.tsx', { eager: true }) as Record<string, Record<string, unknown>>

/** The two frames are not glyphs themselves; the exception list is deliberately short and explicit. */
const FRAMES = new Set(['Icon', 'Shape'])
const SHAPES = new Set(['StateCanceledIcon', 'StateDotIcon', 'StateRingIcon', 'StateRunningIcon', 'StateTriangleIcon'])
const SPECIAL = new Set(['NavIcon', 'KowMark', 'ErrorIcon', 'CheckboxMarkIcon'])

const STROKE_ICONS = Object.entries(exported)
  .filter(([name, value]) => typeof value === 'function' && !FRAMES.has(name) && !SHAPES.has(name) && !SPECIAL.has(name))
  .map(([name]) => name)

function draw(node: ReactElement): SVGSVGElement {
  const { container } = render(node)
  const svg = container.querySelector('svg')
  expect(svg).not.toBeNull()
  return svg as SVGSVGElement
}

describe('the folder and its barrel', () => {
  test('every file is exported from index.ts under its own name', () => {
    for (const [path, module] of Object.entries(modules)) {
      if (path.endsWith('.test.tsx')) continue
      const name = path.slice(2, -4)
      expect(exported[name], `${path} is missing from index.ts`).toBeTypeOf('function')
      expect(exported[name], `${path} exports a different component`).toBe(module[name])
    }
  })

  test("the frame itself wraps its children in the set's one stroke", () => {
    const svg = draw(
      <icons.Icon>
        <path d="M0 0h1" />
      </icons.Icon>,
    )
    expect(svg).toHaveAttribute('viewBox', '0 0 20 20')
    expect(svg).toHaveAttribute('fill', 'none')
    expect(svg).toHaveAttribute('stroke', 'currentColor')
    expect(svg).toHaveAttribute('stroke-width', '1.5')
    expect(svg).toHaveAttribute('stroke-linecap', 'round')
    expect(svg).toHaveAttribute('stroke-linejoin', 'round')
    expect(svg).toHaveAttribute('aria-hidden', 'true')
    expect(svg.children.length).toBe(1)
  })

  test('the shape frame adds nothing but the 10px box', () => {
    const svg = draw(
      <icons.Shape>
        <circle cx="5" cy="5" r="4" />
      </icons.Shape>,
    )
    expect(svg).toHaveAttribute('viewBox', '0 0 10 10')
    expect(svg).toHaveAttribute('aria-hidden', 'true')
    expect(svg).not.toHaveAttribute('fill')
    expect(svg).not.toHaveAttribute('stroke')
    expect(svg).not.toHaveAttribute('stroke-width')
    expect(svg.children.length).toBe(1)
  })
})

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

  test('every pill shape is a bare 10px svg that paints itself', () => {
    for (const name of SHAPES) {
      const Glyph = glyph(name)
      const svg = draw(<Glyph />)
      expect(svg).toHaveAttribute('aria-hidden', 'true')
      expect(svg).toHaveAttribute('viewBox', '0 0 10 10')
      expect(svg).not.toHaveAttribute('fill')
      expect(svg).not.toHaveAttribute('stroke')
      expect(svg.children.length).toBeGreaterThan(0)
    }
  })

  test('the two filled states stay filled', () => {
    for (const name of ['StateDotIcon', 'StateTriangleIcon']) {
      const Glyph = glyph(name)
      const svg = draw(<Glyph />)
      expect(svg.firstElementChild).toHaveAttribute('fill', 'currentColor')
    }
  })

  test('NavIcon draws every side rail destination', () => {
    const names: NavIconName[] = [
      'dashboard',
      'libraries',
      'inspector',
      'jobs',
      'policy',
      'playback',
      'acquisition',
      'logs',
      'issues',
      'apidocs',
      'more',
      'settings',
      'users',
      'apps',
    ]
    for (const name of names) {
      const svg = draw(<icons.NavIcon name={name} />)
      expect(svg).toHaveAttribute('aria-hidden', 'true')
      expect(svg).toHaveAttribute('viewBox', '0 0 20 20')
      expect(svg.children.length).toBeGreaterThan(0)
    }
  })

  test('the 14px error glyph keeps its flat caps so its dot does not swell', () => {
    const svg = draw(<icons.ErrorIcon />)
    expect(svg).toHaveAttribute('aria-hidden', 'true')
    expect(svg).toHaveAttribute('viewBox', '0 0 14 14')
    expect(svg).toHaveAttribute('stroke-width', '1.5')
    expect(svg).not.toHaveAttribute('stroke-linecap')
    expect(svg.children.length).toBe(2)
  })

  test('the mark keeps its own 24px drawing', () => {
    const svg = draw(<icons.KowMark />)
    expect(svg).toHaveAttribute('viewBox', '0 0 24 24')
    expect(svg).toHaveAttribute('width', '22')
    expect(svg).toHaveAttribute('height', '22')
    expect(svg).toHaveAttribute('stroke-width', '2')
    expect(svg).toHaveAttribute('stroke-linecap', 'square')
    expect(svg.children.length).toBe(1)
  })
})
