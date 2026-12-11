import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { readScheme } from '@kow/shared'
import { ColorScheme } from './ColorScheme'

const width = (phone: boolean) => vi.stubGlobal('matchMedia', vi.fn((query: string) => ({ matches: phone && query.includes('max-width: 760px'), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn() })))

beforeEach(() => localStorage.clear())
afterEach(() => { cleanup(); vi.unstubAllGlobals(); document.documentElement.removeAttribute('data-scheme') })

test('on a phone the schemes are a radio group of five dots; a tap saves one and checks it', () => {
  width(true)
  render(<ColorScheme />)
  const group = screen.getByRole('radiogroup', { name: 'Color scheme' })
  expect(group).toHaveClass('kow-swatches')
  const radios = screen.getAllByRole('radio')
  expect(radios.map((r) => r.textContent)).toEqual(['Moss', 'Ocean', 'Canyon', 'Nebula', 'Blossom'])
  expect(screen.getByRole('radio', { name: 'Moss' })).toHaveAttribute('aria-checked', 'true')
  // Each dot names its scheme, so schemes.css gives it that scheme's colours.
  expect(radios.map((r) => r.querySelector('[data-swatch]')?.getAttribute('data-swatch'))).toEqual(['moss', 'ocean', 'canyon', 'nebula', 'blossom'])

  fireEvent.click(screen.getByRole('radio', { name: 'Nebula' }))
  expect(readScheme()).toBe('nebula')
  expect(document.documentElement.dataset.scheme).toBe('nebula')
  expect(screen.getByRole('radio', { name: 'Nebula' })).toHaveAttribute('aria-checked', 'true')
  expect(screen.getByRole('radio', { name: 'Nebula' })).toHaveAttribute('tabindex', '0')
  expect(screen.getByRole('radio', { name: 'Moss' })).toHaveAttribute('aria-checked', 'false')
  expect(screen.getByRole('radio', { name: 'Moss' })).toHaveAttribute('tabindex', '-1')
})

test('on a phone ArrowRight moves to the next scheme and chooses it', () => {
  width(true)
  render(<ColorScheme />)
  const moss = screen.getByRole('radio', { name: 'Moss' })
  moss.focus()
  fireEvent.keyDown(moss, { key: 'ArrowRight' })
  const ocean = screen.getByRole('radio', { name: 'Ocean' })
  expect(ocean).toHaveAttribute('aria-checked', 'true')
  expect(ocean).toHaveFocus()
  expect(readScheme()).toBe('ocean')
  fireEvent.keyDown(ocean, { key: 'ArrowLeft' })
  fireEvent.keyDown(screen.getByRole('radio', { name: 'Moss' }), { key: 'ArrowLeft' })
  expect(screen.getByRole('radio', { name: 'Blossom' })).toHaveFocus()
  expect(readScheme()).toBe('blossom')
})

test('on a wide screen the schemes stay a Segmented', () => {
  width(false)
  render(<ColorScheme />)
  expect(screen.getByRole('radiogroup', { name: 'Color scheme' })).toHaveClass('kow-segmented')
  fireEvent.click(screen.getByRole('radio', { name: 'Canyon' }))
  expect(readScheme()).toBe('canyon')
})
