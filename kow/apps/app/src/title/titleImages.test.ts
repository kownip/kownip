import { afterEach, expect, test, vi } from 'vitest'
import { heroSrc, logoSrc, sheetStillSrc, thumbSrc } from './titleImages'

const screen = (width: number, height: number, dpr: number) => {
  vi.stubGlobal('innerWidth', width); vi.stubGlobal('innerHeight', height); vi.stubGlobal('devicePixelRatio', dpr)
}
afterEach(() => vi.unstubAllGlobals())

test('a hero asks for the width of the window, up to 1920', () => {
  screen(390, 844, 1)
  expect(heroSrc('/images/movies/m1/backdrop?v=1')).toBe('/images/movies/m1/backdrop?v=1&w=1280')
  screen(1440, 900, 1)
  expect(heroSrc('/images/movies/m1/backdrop')).toBe('/images/movies/m1/backdrop?w=1920')
  screen(3440, 1440, 1)
  expect(heroSrc('/images/movies/m1/backdrop')).toBe('/images/movies/m1/backdrop?w=1920')
  expect(heroSrc(undefined)).toBeUndefined()
})

test('the clear art, a list thumbnail and the details still each have their own width', () => {
  screen(1440, 900, 1)
  expect(logoSrc('/images/movies/m1/logo')).toBe('/images/movies/m1/logo?w=640')
  expect(thumbSrc('/images/episodes/e1/thumb')).toBe('/images/episodes/e1/thumb?w=320')
  expect(sheetStillSrc('/images/episodes/e1/still')).toBe('/images/episodes/e1/still?w=640')
  screen(390, 844, 3)
  expect(thumbSrc('/images/episodes/e1/thumb')).toBe('/images/episodes/e1/thumb?w=640')
  expect(sheetStillSrc('/images/episodes/e1/still')).toBe('/images/episodes/e1/still?w=1280')
})
