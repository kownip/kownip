// @vitest-environment node
/// <reference types="node" />
import { readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

// Read from disk because vitest blanks imported CSS, and jsdom has no layout to measure.
const css = (file: string) => readFileSync(new URL(file, import.meta.url), 'utf8')

test('a phone header with a gear gives the tools their own column, so a long note cannot push them over it', () => {
  expect(css('components/SectionNav.css')).toMatch(/\.page-head:has\(> \.kow-page-title \.section-gear\) \{[^}]*grid-template-columns: minmax\(0, 1fr\) auto;/)
})

test('on a phone the job page actions shrink to the row and wrap, against the title row rule that keeps them whole', () => {
  expect(css('pages/JobPage.css')).toMatch(/\.job-detail \.kow-page-title:not\(:has\(\.toolbar\)\) > \.job-heading-actions \{ flex: 0 1 auto; flex-wrap: wrap; min-width: 0; \}/)
  expect(css('../../../../packages/shared/src/components/PageHeader.css')).toMatch(/\.kow-page-title:not\(:has\(\.toolbar\)\) > :not\(h1, \.title-stack\) \{ flex: none;/)
})
