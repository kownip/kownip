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
