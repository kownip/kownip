import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Hero, HeroTitle } from './Hero'

afterEach(cleanup)

it('keeps a single scrim above both images when the hero artwork changes', () => {
  const { container, rerender } = render(<Hero label="First" art="red">First</Hero>)
  const firstPicture = container.querySelector('.hero-fill > .hero-picture')
  rerender(<Hero label="Second" art="blue">Second</Hero>)
  const fill = container.querySelector('.hero-fill')!
  expect(fill.querySelectorAll('.hero-scrim')).toHaveLength(1)
  expect(fill.lastElementChild).toHaveClass('hero-scrim')
  expect((fill.querySelector('.hero-outgoing .hero-picture') as HTMLElement).style.background).toContain('red')
  expect((fill.querySelector(':scope > .hero-picture') as HTMLElement).style.background).toContain('blue')
  expect(fill.querySelector(':scope > .hero-picture')).not.toBe(firstPicture)
  rerender(<Hero label="Third" art="green">Third</Hero>)
  expect((fill.querySelector('.hero-outgoing .hero-picture') as HTMLElement).style.background).toContain('blue')
  expect((fill.querySelector(':scope > .hero-picture') as HTMLElement).style.background).toContain('green')
})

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

it('measures the text block again when only its padding changes', () => {
  const height = vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(340)
  // A change of padding alone is a change of the border box only.
  const paddingChanges: (() => void)[] = []
  vi.stubGlobal('ResizeObserver', class {
    constructor(private readonly changed: () => void) {}
    observe(_: Element, options?: ResizeObserverOptions) { if (options?.box === 'border-box') paddingChanges.push(this.changed) }
    disconnect() {}
  })
  try {
    render(<Hero label="First" art="red">First</Hero>)
    height.mockReturnValue(700)
    act(() => paddingChanges.forEach((changed) => changed()))
    expect(screen.getByRole('region', { name: 'First' }).style.getPropertyValue('--foot')).toBe('700px')
  } finally { vi.unstubAllGlobals(); height.mockRestore() }
})

describe('HeroTitle', () => {
  it('uses the logo as the accessible heading', () => {
    render(<HeroTitle title="Example title" src="/logo.png" />)
    expect(screen.getByRole('heading', { name: 'Example title' }).querySelector('img')).toBeTruthy()
    expect(screen.queryByText('Example title')).toBeNull()
  })

  it('keeps the title available if the logo fails to load', () => {
    render(<HeroTitle title="Example title" src="/logo.png" />)
    const logo = screen.getByRole('img', { name: 'Example title' })
    fireEvent.error(logo)
    expect(screen.queryByRole('img')).toBeNull()
    expect(screen.getByRole('heading', { name: 'Example title' })).toBeTruthy()
  })

  it('uses text when no logo is available', () => {
    render(<HeroTitle title="Example title" />)
    expect(screen.getByRole('heading', { name: 'Example title' }).textContent).toBe('Example title')
  })
})
