import { afterEach, expect, test, vi } from 'vitest'
import { installSheen } from './sheen'

const media = (matches: Record<string, boolean>) =>
  vi.stubGlobal('matchMedia', (q: string) => ({ matches: matches[q] ?? false }))

afterEach(() => {
  vi.unstubAllGlobals()
  document.documentElement.removeAttribute('data-sheen')
})

test('a mouse turns the sheen on, and undoing it turns it off', () => {
  media({ '(hover: hover) and (pointer: fine)': true })
  const off = installSheen()
  expect(document.documentElement.hasAttribute('data-sheen')).toBe(true)
  off()
  expect(document.documentElement.hasAttribute('data-sheen')).toBe(false)
})

test('no mouse (a phone or a TV) leaves it off', () => {
  media({})
  installSheen()
  expect(document.documentElement.hasAttribute('data-sheen')).toBe(false)
})

test('reduced motion leaves it off', () => {
  media({ '(hover: hover) and (pointer: fine)': true })
  document.documentElement.setAttribute('data-reduced-motion', '')
  installSheen()
  expect(document.documentElement.hasAttribute('data-sheen')).toBe(false)
})

test('it follows reduced motion while the app runs', async () => {
  media({ '(hover: hover) and (pointer: fine)': true })
  const root = document.documentElement
  const off = installSheen()
  root.setAttribute('data-reduced-motion', '')
  await vi.waitFor(() => expect(root.hasAttribute('data-sheen')).toBe(false))
  root.removeAttribute('data-reduced-motion')
  await vi.waitFor(() => expect(root.hasAttribute('data-sheen')).toBe(true))
  off()
  expect(root.hasAttribute('data-sheen')).toBe(false)
})
