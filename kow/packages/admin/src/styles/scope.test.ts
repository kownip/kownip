// @vitest-environment node
/// <reference types="node" />
import { readdirSync, readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

const WRAP = ':where(html[data-app="admin"]) {'
const src = new URL('..', import.meta.url)

// Admin styles are global CSS, so each file sits inside the admin wrapper (zero specificity, so the
// cascade is unchanged). `useAdminRoot` sets the attribute while the portal is mounted, which keeps
// these rules off the client's screens. The files are read from disk because vitest blanks CSS that is
// imported (even with ?raw).
test('every admin stylesheet is wrapped in the admin scope', () => {
  const sheets = readdirSync(src, { recursive: true, encoding: 'utf8' }).filter((file) => file.endsWith('.css'))
  expect(sheets.length).toBeGreaterThan(10)
  expect(sheets.filter((file) => !readFileSync(new URL(file, src), 'utf8').includes(WRAP))).toEqual([])
})
