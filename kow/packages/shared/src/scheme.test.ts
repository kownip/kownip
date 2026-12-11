import { afterEach, expect, test } from 'vitest'
import { DEFAULT_SCHEME, SCHEMES, installScheme, readScheme, saveScheme } from './scheme'

afterEach(() => {
  localStorage.clear()
  document.documentElement.removeAttribute('data-scheme')
})

test('nothing saved, or something that is not on the list, reads as the default', () => {
  expect(readScheme()).toBe(DEFAULT_SCHEME)
  localStorage.setItem('kow-scheme', 'hotpink')
  expect(readScheme()).toBe(DEFAULT_SCHEME)
})

test('every listed scheme saves, reads back and lands on <html>', () => {
  for (const { id } of SCHEMES) {
    saveScheme(id)
    expect(readScheme()).toBe(id)
    expect(document.documentElement.getAttribute('data-scheme')).toBe(id)
  }
})

test('install applies the saved scheme', () => {
  localStorage.setItem('kow-scheme', 'nebula')
  installScheme()
  expect(document.documentElement.getAttribute('data-scheme')).toBe('nebula')
})

test('a scheme saved under its old name still applies', () => {
  localStorage.setItem('kow-scheme', 'amber')
  expect(readScheme()).toBe('canyon')
})
