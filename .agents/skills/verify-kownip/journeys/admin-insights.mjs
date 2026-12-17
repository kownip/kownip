// Feature map: features/admin-insights.md. The viewer plays a film to the end; moss records the session, and the
// admin's Insights page shows it: every tab at ultrawide (2560), desktop (1440) and phone (390), with no error and no
// sideways scroll.
// Run: node <skill>/bin/verify-kownip.mjs launch --fresh, then drive admin-insights
const TABS = ['Live', 'Playback', 'Titles', 'Library', 'People', 'Devices', 'Bandwidth', 'Problems']
const VIEWPORTS = [['ultrawide', { width: 2560, height: 1080 }], ['desktop', { width: 1440, height: 900 }], ['phone', null]]
const BROKEN = /^(Not found|Couldn't load.*|Could not load.*|Something went wrong.*)$/m

export default async function adminInsights({ page, open, app, api, expect, step, evidence, saveJson }) {
  const admin = await api('admin')

  step('ins-record: the viewer plays Test Movie (20 s) to the end')
  const libraries = (await admin.get('/api/v1/libraries')).items
  const films = libraries.find((l) => l.kind === 'movies')
  const movie = (await admin.get(`/api/v1/libraries/${films.id}/titles`)).items.find((i) => i.title === 'Test Movie')
  await page.goto(app(`/title/${movie.id}`))
  const [start] = await Promise.all([
    page.waitForResponse((r) => /\/api\/v1\/items\/[^/]+\/playback$/.test(new URL(r.url()).pathname) && r.request().method() === 'POST'),
    page.getByRole('button', { name: /^(Play|Resume|Continue|Watch again)/ }).first().click(),
  ])
  expect(start.ok()).toBe(true)
  const player = page.getByLabel('Player', { exact: true })
  await expect(player).toBeVisible()
  await expect(player).not.toHaveAttribute('data-boot', /.*/, { timeout: 30_000 })
  // The film is 20 s long. The player saves every 10 s of play and on pause; its remux of this file stalls at 20.02 s of
  // a declared 20.08 s with no pause or ended event (the end save never comes). So the viewer pauses in the last second,
  // and that pause save (over 90%) marks the film finished.
  await expect.poll(() => page.evaluate(() => document.querySelector('video')?.currentTime ?? 0), { timeout: 60_000, intervals: [250] }).toBeGreaterThanOrEqual(19)
  await page.keyboard.press('k')
  await expect.poll(() => page.evaluate(() => document.querySelector('video')?.paused)).toBe(true)
  await evidence(page, 'ins-record.player')

  step('ins-record: within one recorder pass (30 s) the admin API counts one completed play')
  let body
  await expect.poll(async () => {
    body = await admin.get('/api/v1/admin/insights/playback')
    return body.summary.plays
  }, { timeout: 75_000, intervals: [3000] }).toBeGreaterThanOrEqual(1)
  saveJson('ins-record.playback', body)
  expect(body.summary.movie_plays).toBeGreaterThanOrEqual(1)
  expect(body.summary.completed).toBeGreaterThanOrEqual(1)
  // The player reads the whole 20 s film at once; its progress saves carry the watch time (features/admin-insights.md).
  expect(body.summary.watch_ms).toBeGreaterThanOrEqual(15_000)
  expect(body.range.history_since).not.toBeNull()
  for (const tab of ['titles', 'library', 'people', 'devices', 'bandwidth', 'problems']) {
    saveJson(`ins-record.${tab}`, await admin.get(`/api/v1/admin/insights/${tab}`))
  }

  for (const [device, size] of VIEWPORTS) {
    step(`ins-tabs: every tab at ${device}`)
    const p = await open('admin', { phone: device === 'phone' })
    if (size) await p.setViewportSize(size)
    const problems = []
    p.on('pageerror', (e) => problems.push(`script error: ${String(e).split('\n')[0]}`))
    p.on('response', (r) => { if (r.status() >= 400 && r.url().includes('/api/v1/admin/insights')) problems.push(`${r.status()} ${new URL(r.url()).pathname}`) })
    await p.goto(app('/admin/insights'))
    await expect(p.getByRole('heading', { name: 'Insights', level: 1 })).toBeVisible()
    // ins-live: the page opens on the Live tab (the open sessions; none after the play ended).
    await expect(p.getByRole('tab', { name: 'Live', exact: true })).toHaveAttribute('aria-selected', 'true')
    for (const tab of TABS) {
      await p.getByRole('tab', { name: tab, exact: true }).click()
      await p.waitForLoadState('networkidle', { timeout: 8000 }).catch(() => {})
      await p.waitForTimeout(500) // the tab panel settles after its data arrives
      await expect(p.locator('.ins-tab[aria-busy="true"]')).toHaveCount(0, { timeout: 15_000 })
      const text = await p.locator('main').innerText()
      if (BROKEN.test(text)) problems.push(`${tab}: ${text.match(BROKEN)[0]}`)
      const overflow = await p.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)
      if (overflow > 1) problems.push(`${tab} at ${device}: scrolls sideways by ${overflow}px`)
      await evidence(p, `ins-tabs.${device}.${tab.toLowerCase()}`, { fullPage: true })
    }
    if (device === 'desktop') {
      step('ins-tabs: the Playback tab shows the play, the Titles tab ranks Test Movie')
      await p.getByRole('tab', { name: 'Playback', exact: true }).click()
      await expect(p.getByRole('figure').first()).toBeVisible()
      await p.getByRole('tab', { name: 'Titles', exact: true }).click()
      await expect(p.getByText('Test Movie').first()).toBeVisible()
      await p.getByRole('tab', { name: 'People', exact: true }).click()
      await expect(p.getByText(/^verify/).first()).toBeVisible()
    }
    saveJson(`ins-tabs.${device}.problems`, problems)
    expect(problems).toEqual([])
    await p.close()
  }
}
