import { describe, expect, test } from 'vitest'
import { imageSrcSet, imageWidthFor, posterSrc, snapImageWidth, withImageWidth } from '..'

describe('sized pictures', () => {
  test('a width snaps up to the smallest copy moss serves, and stops at 1920', () => {
    expect([1, 320, 321, 640, 700, 960, 1000, 1280, 1281, 1920, 3440].map(snapImageWidth)).toEqual([320, 320, 640, 640, 960, 960, 1280, 1280, 1920, 1920, 1920])
  })

  test('a layout width becomes device pixels first', () => {
    expect(imageWidthFor(168, 1)).toBe(320)
    expect(imageWidthFor(168, 2)).toBe(640)
    expect(imageWidthFor(390, 3)).toBe(1280)
    expect(imageWidthFor(1440, 1)).toBe(1920)
    expect(imageWidthFor(3440, 1)).toBe(1920)
  })

  test('w joins the query a picture already has', () => {
    expect(withImageWidth('/images/movies/m1/poster', 640)).toBe('/images/movies/m1/poster?w=640')
    expect(withImageWidth('/images/signin/0?v=abc', 640)).toBe('/images/signin/0?v=abc&w=640')
    expect(withImageWidth(undefined, 640)).toBeUndefined()
  })

  test('a provider picture is left as it is', () => {
    expect(withImageWidth('https://image.tmdb.org/t/p/w500/a.jpg', 640)).toBe('https://image.tmdb.org/t/p/w500/a.jpg')
    expect(imageSrcSet('https://image.tmdb.org/t/p/w500/a.jpg')).toBeUndefined()
    expect(withImageWidth('https://moss.test/images/series/s1/poster', 320)).toBe('https://moss.test/images/series/s1/poster?w=320')
  })

  test('the srcset lists every width, each keeping the query', () => {
    expect(imageSrcSet('/images/signin/1?v=9')).toBe('/images/signin/1?v=9&w=320 320w, /images/signin/1?v=9&w=640 640w, /images/signin/1?v=9&w=960 960w, /images/signin/1?v=9&w=1280 1280w, /images/signin/1?v=9&w=1920 1920w')
  })

  test('posterSrc adds the API base and, when asked, the width', () => {
    expect(posterSrc('/images/movies/m1/poster', 'http://x')).toBe('http://x/images/movies/m1/poster')
    expect(posterSrc('/images/movies/m1/poster', '', 960)).toBe('/images/movies/m1/poster?w=960')
    expect(posterSrc('https://image.tmdb.org/a.jpg', '', 960)).toBe('https://image.tmdb.org/a.jpg')
  })
})
