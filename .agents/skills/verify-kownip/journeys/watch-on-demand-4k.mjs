// Feature map: features/watch-on-demand-4k.md. A new server gets a 4K film by a request, imports it on demand
// (nothing on disk), and the film plays and seeks in the browser.
// Run after `launch --usenet`: node <skill>/bin/verify-kownip.mjs drive watch-on-demand-4k
// VERIFY_MOVIE and VERIFY_MOVIE_QUERY choose another film (default: Avengers: Endgame, a 4K HDR remux on the indexers).
import { readdirSync } from 'node:fs'
import { join } from 'node:path'

const MOVIE = process.env.VERIFY_MOVIE ?? 'Avengers: Endgame'
const QUERY = process.env.VERIFY_MOVIE_QUERY ?? 'Avengers Endgame'
const PROFILE = 'Ultra-HD'
const LIBRARY = 'Movies 4K'
const GRAB_MINUTES = 20

export default async function watchOnDemand4k({ page, open, app, expect, step, evidence, saveJson, api, state }) {
  if (!state.usenet) throw new Error('this journey needs `launch --usenet` (a Usenet client and indexers)')
  const admin = await api('admin')
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

  step('add-request: as the admin, request the film in the Ultra-HD profile from its search card')
  const adminPage = await open('admin')
  const online = adminPage.waitForResponse((r) => r.url().includes('/api/v1/search/online') && r.ok(), { timeout: 30_000 })
  await adminPage.goto(app(`/search?q=${encodeURIComponent(QUERY)}`))
  await online
  const notOwned = adminPage.getByRole('region', { name: 'Not in your library' })
  await notOwned.getByRole('button', { name: new RegExp(`^${MOVIE}`) }).first().click()
  const card = adminPage.getByRole('dialog', { name: new RegExp(MOVIE) })
  await expect(card).toBeVisible()
  await card.getByRole('button', { name: 'Request…' }).click()
  const form = adminPage.getByRole('dialog', { name: 'Request movie' })
  await expect(form).toBeVisible()
  await form.getByRole('button', { name: /^Quality profile:/ }).click()
  await adminPage.getByRole('menuitemradio', { name: PROFILE }).click()
  await expect(form.getByRole('button', { name: `Quality profile: ${PROFILE}` })).toBeVisible()
  // One library fits a film here, so the field is a static group, not a menu button.
  await expect(form.getByLabel(`Library: ${LIBRARY}`)).toBeVisible()
  await evidence(adminPage, 'add-request-form')
  const [created] = await Promise.all([
    adminPage.waitForResponse((r) => r.url().endsWith('/api/v1/requests') && r.request().method() === 'POST'),
    form.getByRole('button', { name: 'Request', exact: true }).click(),
  ])
  if (!created.ok()) throw new Error(`POST /api/v1/requests: ${created.status()} ${await created.text()}`)
  const request = await created.json()
  saveJson('add-request', request)

  step(`add-import: moss searches, grabs and imports the film on demand (at most ${GRAB_MINUTES} min)`)
  let grab
  for (const end = Date.now() + GRAB_MINUTES * 60_000; Date.now() < end; await sleep(5000)) {
    const grabs = (await admin.get(`/api/v1/admin/grabs?request=${encodeURIComponent(request.id)}`)).items
    grab = grabs.find((g) => g.state === 'imported') ?? grabs[0]
    if (grab?.state === 'imported') break
    if (grab && ['failed', 'import_failed', 'lost', 'removed'].includes(grab.state)) break
  }
  saveJson('add-import.grab', grab ?? null)
  if (grab?.state !== 'imported') throw new Error(`the grab did not import: ${grab ? `${grab.state} ${grab.message ?? ''} (${grab.release_title})` : 'no grab was made'}`)
  const onDisk = readdirSync(join(state.root, 'movies'), { recursive: true }).filter((f) => /\.\w+$/.test(String(f)))
  saveJson('add-import.library-folder', onDisk)
  if (onDisk.length) throw new Error(`an on-demand import wrote files to the library folder: ${onDisk.join(', ')}`)

  step('watch-start: the viewer opens the film from search and presses Play; the picture moves')
  const playback = page.waitForResponse((r) => /\/api\/v1\/items\/[^/]+\/playback$/.test(r.url()) && r.request().method() === 'POST', { timeout: 120_000 })
  await page.goto(app(`/search?q=${encodeURIComponent(QUERY)}`))
  await page.getByRole('button', { name: new RegExp(`^${MOVIE}`) }).first().click()
  await expect(page).toHaveURL(/#\/title\/[^/?]+/)
  await evidence(page, 'watch-title')
  await page.getByRole('button', { name: /^(Play|Resume|Continue)/ }).first().click()
  await expect(page).toHaveURL(/#\/watch\/[^/?]+/)
  const answer = await playback
  saveJson('watch-start.playback', { status: answer.status(), body: await answer.json().catch(() => null) })
  if (!answer.ok()) throw new Error(`playback start: ${answer.status()}`)

  const player = page.getByLabel('Player', { exact: true })
  const video = player.locator('video')
  const failure = page.getByText("Can't play this")
  /** Waits until the video plays past `from` + 2 s; a player error fails with its technical details. */
  const playsFrom = async (from, label) => {
    const end = Date.now() + 90_000
    for (;;) {
      if (await failure.isVisible()) {
        const details = page.getByText('Technical details')
        if (await details.isVisible()) await details.click()
        await evidence(page, `${label}-error`)
        throw new Error(`the player shows "Can't play this": ${(await page.locator('body').innerText()).replace(/\s+/g, ' ').slice(0, 600)}`)
      }
      const t = await video.evaluate((v) => v.currentTime).catch(() => 0)
      if (t >= from + 2) return t
      if (Date.now() > end) throw new Error(`the video did not play past ${from + 2} s in 90 s (at ${t} s)`)
      await sleep(500)
    }
  }
  await expect(player).toBeVisible()
  const started = await playsFrom(0, 'watch-start')
  const facts = await video.evaluate((v) => ({ currentTime: v.currentTime, duration: v.duration, width: v.videoWidth, height: v.videoHeight, error: v.error?.code ?? null }))
  saveJson('watch-start.video', facts)
  await evidence(page, 'watch-start')
  if (facts.height < 2000) step(`note: the picture is ${facts.width}x${facts.height}, not 4K (the server converted it)`)

  step('watch-seek: seek to the middle with the Seek slider; it plays on from there')
  const box = await video.boundingBox()
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
  await expect(player).toHaveAttribute('data-up', /.*/)
  const slider = player.getByRole('slider', { name: 'Seek' })
  const bar = await slider.boundingBox()
  await page.mouse.click(bar.x + bar.width / 2, bar.y + bar.height / 2)
  const middle = facts.duration / 2
  await expect.poll(() => video.evaluate((v) => v.currentTime), { timeout: 30_000 }).toBeGreaterThan(middle * 0.9)
  const seeked = await playsFrom(await video.evaluate((v) => v.currentTime), 'watch-seek')
  saveJson('watch-seek.video', { started, seeked, duration: facts.duration })
  await evidence(page, 'watch-seek')
}
