// @vitest-environment node
/// <reference types="node" />
import { readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

// Read from disk because vitest blanks imported CSS.
const css = readFileSync(new URL('HomePage.css', import.meta.url), 'utf8')

test('the wide Home page cannot scroll sideways into the carousel neighbours or grow to its widest row', () => {
  expect(css).toMatch(/\.hm:not\(\.hm--embedded\) \{ overflow-x: clip; \}/)
  expect(css).toMatch(/\.hm-loading \{ display: grid; grid-template-columns: minmax\(0, 1fr\); \}/)
})
