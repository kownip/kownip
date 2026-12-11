import { afterEach, expect, test } from 'vitest'
import { tokenMs } from './time'

afterEach(() => document.documentElement.removeAttribute('style'))

// The style sheet says `150ms`; the production build makes it `.15s`.
test.each([['150ms', 150], ['.15s', 150], [' 0.9s ', 900], ['', 0]])('a time token of "%s" is %d ms', (value, expected) => {
  document.documentElement.style.setProperty('--dur-x', value)
  expect(tokenMs('--dur-x')).toBeCloseTo(expected)
})
