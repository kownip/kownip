#!/usr/bin/env node
// Browser half of features/download-movie-usenet.md, on a running server (kn-dev by default): the admin pages show the
// downloads, a viewer sees the films in the library, and each film plays from search (one seeks to the middle).
//   node .agents/skills/verify-kownip/server/play.mjs "12 Angry Men" "The Shawshank Redemption" "Schindler's List"
// Environment: KOWNIP_URL, VERIFY_LIBRARY (default Movies), VERIFY_VIEWER (default family: a seed user granted the
// library), VERIFY_SEED_DIR, VERIFY_EVIDENCE (as server/download.py). Needs `npm install` in kow/ and Google Chrome.
import { readFileSync, mkdirSync, writeFileSync } from 'node:fs'
import { join, dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const HERE = dirname(fileURLToPath(import.meta.url))
const ROOT = resolve(HERE, '../../../..')
const { chromium } = await import(join(ROOT, 'kow/node_modules/playwright/index.mjs'))
const BASE = (process.env.KOWNIP_URL ?? 'https://kn-dev.kownip.com').replace(/\/$/, '')
const SEED = process.env.VERIFY_SEED_DIR ?? join(dirname(ROOT), '.secrets', 'moss-seed')
const E = process.env.VERIFY_EVIDENCE ?? join(ROOT, 'kow/e2e/.state/verify-kownip/evidence', `server-download-${new Date().toISOString().slice(0, 10)}`)
const OUT = join(E, '11-play'); mkdirSync(OUT, { recursive: true })
const VIEWER = process.env.VERIFY_VIEWER ?? 'family'
const TITLES = process.argv.slice(2)
if (TITLES.length === 0) { console.error('usage: play.mjs <film title>...'); process.exit(2) }
const users = JSON.parse(readFileSync(join(SEED, 'users.json'), 'utf8')).users
const cred = (name) => { const u = users.find((x) => x.username === name); return { username: u.username, password: u.password } }
const admin0 = users.find((u) => u.is_admin).username
const app = (route) => `${BASE}/app/#${route}`
const results = []
const check = (id, ok, detail) => { results.push({ id, ok, detail }); console.log(`${ok ? 'PASS' : 'FAIL'} ${id}: ${detail}`) }
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const browser = await chromium.launch({ channel: 'chrome', headless: true })
async function open(who) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } })
  const res = await context.request.post(`${BASE}/api/v1/auth/login`, { data: cred(who) })
  if (!res.ok()) throw new Error(`sign-in ${who}: ${res.status()}`)
  const page = await context.newPage()
  page.on('pageerror', (e) => writeFileSync(join(OUT, `${who}-pageerror.txt`), String(e) + '\n', { flag: 'a' }))
  return page
}
async function evidence(page, label) {
  await page.screenshot({ path: join(OUT, `${label}.png`) })
  const aria = await page.locator('body').ariaSnapshot().catch(() => '')
  writeFileSync(join(OUT, `${label}.aria.txt`), `${page.url()}\n\n${aria}`)
  return aria
}

try {
  const libs = await (await (await browser.newContext()).request.post(`${BASE}/api/v1/auth/login`, { data: cred(admin0) })).json().then(async (j) => (await fetch(`${BASE}/api/v1/libraries`, { headers: { authorization: `Bearer ${j.token}` } })).json())
  const LIB = libs.items.find((l) => l.name === (process.env.VERIFY_LIBRARY ?? 'Movies'))?.id
  if (!LIB) throw new Error('no library named ' + (process.env.VERIFY_LIBRARY ?? 'Movies'))
  // 1. Admin pages that summarise the downloads.
  const admin = await open(admin0)
  for (const [label, route, expectText] of [
    ['ui-admin-libraries', '/admin/libraries', new RegExp(process.env.VERIFY_LIBRARY ?? 'Movies')],
    ['ui-admin-requests', '/admin/requests', new RegExp(TITLES.map((t) => t.split(' ').pop()).join('|'))],
    ['ui-admin-download-history', '/admin/download/history', new RegExp(TITLES.map((t) => t.split(' ').pop()).join('|'))],
    ['ui-admin-queue', '/admin/download', /.*/],
    ['ui-admin-insights', '/admin/insights', /.*/],
    ['ui-admin-dashboard', '/admin/dashboard', new RegExp(process.env.VERIFY_LIBRARY ?? 'Movies')],
  ]) {
    await admin.goto(app(route))
    await admin.waitForLoadState('networkidle').catch(() => {})
    await sleep(1500)
    const aria = await evidence(admin, label)
    check(label, expectText.test(aria), `${route}: ${expectText} ${expectText.test(aria) ? 'found' : 'NOT found'} in the page`)
  }

  // 2. A non-admin user sees the three films in the library.
  const viewer = await open(VIEWER)
  await viewer.goto(app(`/library/${LIB}`))
  await viewer.waitForLoadState('networkidle').catch(() => {})
  await sleep(2000)
  const libAria = await evidence(viewer, 'ui-viewer-library')
  const seen = TITLES.filter((t) => libAria.includes(t))
  check('ui-viewer-library', seen.length === TITLES.length, `${VIEWER} sees ${seen.length}/${TITLES.length} films: ${seen.join(', ')}`)

  // 3. Play each film for a few seconds as the family user, then seek to the middle of one.
  for (const [i, title] of TITLES.entries()) {
    const q = title.replace(/^The /, '').toLowerCase()
    const page = viewer
    const slug = q.replace(/\W+/g, '-')
    await page.goto(app(`/search?q=${encodeURIComponent(q)}`))
    const hit = page.getByRole('region', { name: 'In your library' }).getByRole('button', { name: new RegExp(`^${title.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`) }).first()
    await hit.waitFor({ timeout: 20_000 })
    await hit.click()
    // Since late 2026-12 a search hit opens a details dialog; its Open button goes to the title page.
    const open = page.getByRole('dialog').getByRole('link', { name: 'Open', exact: true })
    await open.waitFor({ timeout: 20_000 })
    await evidence(page, `ui-details-${slug}`)
    await open.click()
    for (const end = Date.now() + 20_000; !/#\/title\/[^/?]+/.test(page.url()); await sleep(200)) {
      if (Date.now() > end) throw new Error(`the title page did not open from search for ${title}: at ${page.url()}`)
    }
    await evidence(page, `ui-title-${slug}`)
    const playback = page.waitForResponse((r) => /\/api\/v1\/items\/[^/]+\/playback$/.test(r.url()) && r.request().method() === 'POST', { timeout: 60_000 })
    await page.getByRole('button', { name: /^(Play|Resume|Continue)/ }).first().click()
    const answer = await playback
    const body = await answer.json().catch(() => null)
    writeFileSync(join(OUT, `ui-play-${slug}.playback.json`), JSON.stringify({ status: answer.status(), body }, null, 1))
    const video = page.getByLabel('Player', { exact: true }).locator('video')
    const end = Date.now() + 90_000
    let t = 0
    while (Date.now() < end) {
      t = await video.evaluate((v) => v.currentTime).catch(() => 0)
      if (t >= 3) break
      if (await page.getByText("Can't play this").isVisible().catch(() => false)) break
      await sleep(500)
    }
    const facts = await video.evaluate((v) => ({ currentTime: v.currentTime, duration: v.duration, width: v.videoWidth, height: v.videoHeight, error: v.error?.code ?? null })).catch(() => ({}))
    writeFileSync(join(OUT, `ui-play-${slug}.video.json`), JSON.stringify(facts, null, 1))
    await evidence(page, `ui-play-${slug}`)
    check(`ui-play[${title}]`, answer.ok() && facts.currentTime >= 3 && !facts.error,
      `playback ${answer.status()}, ${facts.width}x${facts.height}, played to ${Math.round(facts.currentTime ?? 0)} s of ${Math.round(facts.duration ?? 0)} s`)
    if (i === TITLES.length - 1 && facts.duration > 60) {
      const target = facts.duration / 2
      await video.evaluate((v, to) => { v.currentTime = to }, target)
      const end2 = Date.now() + 60_000
      let t2 = 0
      while (Date.now() < end2) { t2 = await video.evaluate((v) => v.currentTime).catch(() => 0); if (t2 >= target + 3) break; await sleep(500) }
      await evidence(page, `ui-seek-${slug}`)
      check(`ui-seek[${title}]`, t2 >= target + 3, `seeked to ${Math.round(target)} s, playing at ${Math.round(t2)} s`)
    }
    await page.goto(app('/'))
  }
  // The plays above are recorded: Admin › Playback lists one row per film for the viewer.
  await admin.goto(app('/admin/history'))
  await admin.waitForLoadState('networkidle').catch(() => {})
  const viewerName = users.find((u) => u.username === VIEWER).display_name
  await admin.getByRole('row', { name: new RegExp(viewerName) }).first().waitFor({ timeout: 20_000 }).catch(() => {})
  const rows = await admin.getByRole('row').evaluateAll((els) => els.map((e) => e.textContent ?? ''))
  const played = TITLES.filter((t) => rows.some((r) => r.includes(viewerName) && r.includes(t)))
  await evidence(admin, 'ui-admin-playback-history')
  check('ui-plays-recorded', played.length === TITLES.length, `Admin › Playback has a ${viewerName} row for ${played.length}/${TITLES.length} films`)
} catch (e) {
  check('ui-script', false, String(e).slice(0, 400))
} finally {
  await browser.close()
  writeFileSync(join(OUT, 'checks.json'), JSON.stringify(results, null, 1))
  console.log(`\n${results.filter((r) => r.ok).length}/${results.length} checks passed; evidence in ${OUT}`)
  process.exitCode = results.every((r) => r.ok) ? 0 : 1
}
