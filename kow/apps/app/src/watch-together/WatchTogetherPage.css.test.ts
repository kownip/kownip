// @vitest-environment node
/// <reference types="node" />
import { readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

// Read from disk because vitest blanks imported CSS.
const css = readFileSync(new URL('WatchTogetherPage.css', import.meta.url), 'utf8')

test('the foot moves above the open keyboard while its field has focus, and stays off the hidden-tabs translate', () => {
  expect(css).toContain('html[data-keyboard] .wtp-foot:has(input:focus) { bottom: calc(var(--keyboard-inset, 0px) + 12px); }')
  expect(css).toContain('html[data-phone-tabs]:not([data-keyboard]:has(.wtp-foot input:focus)):has(.ph-rail[data-hidden] .side-rail:not(:focus-within)) .wtp-foot')
})
