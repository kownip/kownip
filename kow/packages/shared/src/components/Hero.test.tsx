import { cleanup, render } from '@testing-library/react'
import { afterEach, expect, it } from 'vitest'
import { Hero } from './Hero'

afterEach(cleanup)

it('keeps complete backdrop layers in order when changes interrupt each other', () => {
  const { container, rerender } = render(<Hero label="First" art="red">First</Hero>)
  const first = container.querySelector('.hero-safari-layer')!
  rerender(<Hero label="Second" art="blue">Second</Hero>)
  let layers = container.querySelectorAll('.hero-safari-layer')
  expect(layers).toHaveLength(2)
  expect(layers[0]).toBe(first)
  expect(layers[1]).toHaveClass('is-entering')
  const second = layers[1]
  rerender(<Hero label="Third" art="green">Third</Hero>)
  layers = container.querySelectorAll('.hero-safari-layer')
  expect(layers).toHaveLength(2)
  expect(layers[0]).toBe(second)
  expect(layers[0]).not.toHaveClass('is-entering')
  for (const [layer, colour] of [[layers[0]!, 'blue'], [layers[1]!, 'green']] as const) {
    expect((layer.querySelector('.hero-wide-blur') as HTMLElement).style.background).toContain(colour)
    expect((layer.querySelector('.hero-picture') as HTMLElement).style.background).toContain(colour)
  }
})
