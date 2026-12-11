// @vitest-environment node
/// <reference types="node" />
import { readdirSync, readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

const root = new URL('../../../../', import.meta.url)
const RESOLVER = 'packages/shared/src/motion/reducedMotion.ts'

/** The source files of every app and package, tests too. */
function sources(): string[] {
  return ['apps/', 'packages/'].flatMap((dir) => readdirSync(new URL(dir, root), { recursive: true, encoding: 'utf8' })
    .filter((file) => /^[^/]+\/src\/.*\.(css|ts|tsx)$/.test(file))
    .map((file) => dir + file))
}

/** `file:line` of each line that matches, outside the resolver. */
function found(pattern: RegExp): string[] {
  return sources().filter((file) => file !== RESOLVER).flatMap((file) => readFileSync(new URL(file, root), 'utf8').split('\n')
    .flatMap((line, index) => (pattern.test(line) ? [`${file}:${index + 1}`] : [])))
}

test('it looks at the source', () => {
  expect(sources()).toContain(RESOLVER)
  expect(sources().length).toBeGreaterThan(300)
})

// The preference overrides the device, so the media query alone gives the wrong answer.
test('only reducedMotion.ts asks the device: CSS uses html[data-reduced-motion] and scripts use reducedMotion()', () => {
  expect(found(new RegExp(['prefers', 'reduced', 'motion'].join('-')))).toEqual([])
})

test('a scroll that a script starts asks scrollBehavior()', () => {
  expect(found(/behaviou?r: ?['"]?smooth|scroll-behavior: ?smooth/).filter((at) => !/\.test\.tsx?:/.test(at))).toEqual([])
})
