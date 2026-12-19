import { readFileSync } from 'node:fs'
import { expect, test } from 'vitest'

// An element below opacity 1 cuts its children off from the picture, so glass in it has no blur until the fade ends. The
// groups of controls set --pl-shown instead, and each control fades itself.
const GROUP = /\.pl-(?:head|mid|foot|tools|vol|corner|corner-top|corner-mid|corner-open|upnext|upnext-row)(?![\w-])[^\s>+~]*$/

test('no rule of the player fades a group of glass controls', () => {
  const css = readFileSync('src/player/PlayerHost.css', 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
  const fades: string[] = []
  for (const [, selector, body] of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (!/(?:^|[;\s])opacity:(?!\s*1\b)/.test(body!)) continue
    // `:is(.pl-head, .pl-foot)` at the end counts as each of its parts.
    const parts = selector!.trim().replace(/:is\(([^()]*)\)$/, (_, list: string) => list).split(/,(?![^()]*\))/)
    if (parts.some((part) => GROUP.test(part.trim()))) fades.push(selector!.trim())
  }
  // The prompt is out of the way while the player opens: it is hidden at once, with no fade.
  expect(fades).toEqual(['.pl[data-opening] :is(.pl-skip, .pl-upnext)'])
})
