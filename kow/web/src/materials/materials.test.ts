import { readdirSync, readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, test } from 'vitest'
import { MATERIAL_PROPERTIES, MATERIAL_ROLES, materialToken } from './materials'

// Every theme is a CSS file next to glass.css. A new one is checked without touching this file.
const THEMES_DIR = join(dirname(fileURLToPath(import.meta.url)), '../../../tokens/themes')

const DECLARATION = /(--mat-[a-z0-9-]+)\s*:/g

const requiredTokens = MATERIAL_ROLES.flatMap((role) =>
  MATERIAL_PROPERTIES.map((prop) => materialToken(role, prop)),
)

/** What a theme is missing, and what it defines outside the contract. */
function checkTheme(css: string) {
  const declared = new Set<string>()
  for (const match of css.matchAll(DECLARATION)) {
    if (match[1]) declared.add(match[1])
  }
  const required = new Set<string>(requiredTokens)
  return {
    missing: requiredTokens.filter((token) => !declared.has(token)),
    unknown: [...declared].filter((token) => !required.has(token)),
  }
}

test('every theme under tokens/themes implements the whole material contract', () => {
  const themes = readdirSync(THEMES_DIR).filter((name) => name.endsWith('.css'))
  expect(themes.length).toBeGreaterThan(0)
  for (const name of themes) {
    const { missing, unknown } = checkTheme(readFileSync(join(THEMES_DIR, name), 'utf8'))
    expect(missing, `${name} is missing material tokens`).toEqual([])
    expect(unknown, `${name} defines tokens outside the contract`).toEqual([])
  }
})

test('a theme missing one required token is reported', () => {
  const sheetBlur = materialToken('sheet', 'blur')
  const css = requiredTokens
    .filter((token) => token !== sheetBlur)
    .map((token) => `${token}: x;`)
    .join('\n')
  expect(checkTheme(css)).toEqual({ missing: [sheetBlur], unknown: [] })
})

test('a --mat token outside the contract is reported', () => {
  const css = `${materialToken('panel', 'fill')}: x;\n--mat-panel-glow: x;`
  expect(checkTheme(css)).toEqual({ missing: expect.any(Array), unknown: ['--mat-panel-glow'] })
})
