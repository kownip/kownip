// The phone layout in WebKit (Safari's engine) at 390 px with touch: the poster's view transition into the title sheet
// and back, the scroll lock, the sheet's open and close, and frame timing while the Home hero and the sheet scroll.
// Runs only in the webkit project (playwright.config.ts).
import { expect, test } from './fixtures'
import { appUrl, leaveCurrentRoom } from './support/watchTogether'
import { ADMIN, servers } from './support/env'
import type { Browser, Page } from '@playwright/test'

test.skip(({ browserName }) => browserName !== 'webkit', 'WebKit only')

async function phone(browser: Browser): Promise<Page> {
  const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true })
  const res = await context.request.post(`${servers().appUrl}/api/v1/auth/login`, { data: ADMIN })
  expect(res.ok()).toBeTruthy()
  const page = await context.newPage()
  await leaveCurrentRoom(page)
  return page
}

/** Counts view transitions and notes which element holds the shared name when each one starts its update. */
async function watchTransitions(page: Page) {
  await page.evaluate(() => {
    const w = window as unknown as { vt: { count: number; named: string[] } }
    w.vt = { count: 0, named: [] }
    const start = document.startViewTransition?.bind(document)
    if (!start) return
    document.startViewTransition = ((cb: () => unknown) => {
      w.vt.count++
      return start(async () => {
        await cb()
        const el = Array.from(document.querySelectorAll<HTMLElement>('[style*="view-transition-name"]')).find((e) => e.style.viewTransitionName === 'title-art')
        w.vt.named.push(el ? el.className : 'none')
      })
    }) as typeof document.startViewTransition
  })
}

const frameGaps = (page: Page, scroll: string) => page.evaluate(async (code) => {
  const target = code === 'window' ? null : document.querySelector<HTMLElement>(code)
  const gaps: number[] = []
  let last = performance.now()
  let y = 0
  await new Promise<void>((done) => {
    const step = (t: number) => {
      gaps.push(t - last)
      last = t
      y += 12
      if (target) target.scrollTop = y; else window.scrollTo(0, y)
      if (gaps.length < 90) requestAnimationFrame(step); else done()
    }
    requestAnimationFrame(step)
  })
  gaps.shift()
  gaps.sort((a, b) => b - a)
  return { longest: gaps.slice(0, 3).map((g) => Math.round(g * 10) / 10), median: Math.round(gaps[Math.floor(gaps.length / 2)]! * 10) / 10, over20: gaps.filter((g) => g > 20).length, frames: gaps.length }
}, scroll)

test('webkit 390 px: a poster grows into the title sheet and back; the scroll lock holds; the sheet opens and closes', async ({ browser }, info) => {
  const page = await phone(browser)
  await page.goto(appUrl('/'))
  await expect(page.locator('.hm-main > .hero')).toBeVisible()
  const supports = await page.evaluate(() => ({ viewTransitions: 'startViewTransition' in document, scrollDriven: CSS.supports('animation-timeline: scroll()') }))
  info.annotations.push({ type: 'webkit-support', description: JSON.stringify(supports) })
  console.log('  webkit support', JSON.stringify(supports))
  await watchTransitions(page)
  // A poster from a shelf after Continue watching (whose wide cards fade instead of growing).
  const card = page.locator('.hm-shelf').nth(1).locator('.hm-open').first()
  await card.evaluate((el) => el.scrollIntoView({ block: 'center', behavior: 'instant' }))
  await page.waitForTimeout(200)
  const before = await page.evaluate(() => window.scrollY)
  await card.tap()
  const sheet = page.locator('.td-sheet-page')
  await expect(sheet).toBeVisible()
  await page.waitForTimeout(900)
  // The scroll lock: the page is pinned at its offset while the sheet is open.
  const locked = await page.evaluate(() => ({ attr: document.documentElement.hasAttribute('data-scroll-locked'), position: document.body.style.position, top: document.body.style.top }))
  expect(locked.attr).toBe(true)
  expect(locked.position).toBe('fixed')
  expect(locked.top).toBe(`-${before}px`)
  if (supports.viewTransitions) {
    const vt = await page.evaluate(() => (window as unknown as { vt: { count: number; named: string[] } }).vt)
    expect(vt.count, 'the open ran in a view transition').toBe(1)
    expect(vt.named[0], 'the sheet picture took the shared name').toContain('td-ph-top')
    expect(await sheet.getAttribute('data-enter'), 'the sheet does not also slide in').toBe('none')
  }
  await page.screenshot({ path: '/tmp/kow-phone-shots/webkit-title-sheet-390.png' })
  // Frame timing while the sheet scrolls.
  const sheetFrames = await frameGaps(page, '.td-sheet-page .drawer-body')
  console.log('  webkit sheet scroll frames', JSON.stringify(sheetFrames))
  await sheet.locator('.drawer-body').evaluate((el) => { el.scrollTop = 0 })
  await sheet.locator('.drawer-head--float').getByRole('button', { name: 'Close' }).tap()
  await expect(sheet).toHaveCount(0)
  await page.waitForTimeout(900)
  expect(await page.evaluate(() => window.scrollY), 'Home is where it was').toBe(before)
  expect(await page.evaluate(() => document.documentElement.hasAttribute('data-scroll-locked'))).toBe(false)
  if (supports.viewTransitions) {
    const vt = await page.evaluate(() => (window as unknown as { vt: { count: number; named: string[] } }).vt)
    expect(vt.count, 'the close ran in a view transition').toBe(2)
    expect(vt.named[1], 'the card took the name back').toContain('hm-art')
  }
  // Back closes it too.
  await card.tap()
  await expect(sheet).toBeVisible()
  await page.waitForTimeout(600)
  await page.goBack()
  await expect(sheet).toHaveCount(0)
  // Frame timing while Home (with the hero) scrolls.
  await page.evaluate(() => window.scrollTo(0, 0))
  const homeFrames = await frameGaps(page, 'window')
  console.log('  webkit home scroll frames', JSON.stringify(homeFrames))
  info.annotations.push({ type: 'frames', description: JSON.stringify({ sheet: sheetFrames, home: homeFrames }) })
  await page.context().close()
})
