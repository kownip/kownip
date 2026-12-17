// Feature map: features/player-debug-info.md. Playback settings → Other settings → Debug info shows the video specs and
// player stats over the picture.
// Run after `launch --fresh`: node <skill>/bin/verify-kownip.mjs drive player-debug-info [--phone]
const FILM = 'Test Movie'

export default async function playerDebugInfo({ page, app, expect, step, evidence, phone, api }) {
  const viewer = await api('viewer')
  const films = (await viewer.get('/api/v1/libraries')).items.find((l) => l.name === 'Films')
  const film = films && (await viewer.get(`/api/v1/libraries/${films.id}/titles`)).items.find((t) => t.title === FILM)
  if (!film) throw new Error(`precondition: no movie ${FILM}; use launch --fresh`)
  const player = page.getByLabel('Player', { exact: true }).and(page.locator('[data-mode]'))
  const panel = player.getByRole('region', { name: 'Debug info' })
  const toggle = page.getByRole('switch', { name: 'Debug info' })
  const value = (section, label) => panel.getByRole('region', { name: section }).locator('div', { has: page.locator('dt', { hasText: new RegExp(`^${label}$`) }) }).locator('dd')
  const started = async () => {
    await expect(player).not.toHaveAttribute('data-boot', /.*/, { timeout: 60_000 })
    await expect(player).not.toHaveAttribute('data-opening', /.*/, { timeout: 30_000 })
  }
  const openOther = async () => {
    const button = player.getByRole('button', { name: 'Playback settings' })
    if (phone) { if (!(await player.getAttribute('data-up'))) await player.locator('video').tap({ position: { x: 195, y: 700 } }) } else await page.mouse.move(640, 360)
    await button.click()
    await page.getByRole('tab', { name: 'Other settings' }).click()
  }

  step('pd-off: Debug info is off at first, and Other settings is the last tab')
  await page.goto(app(`/watch/${film.id}?title=${encodeURIComponent(FILM)}`))
  await started()
  await expect(panel).toHaveCount(0)
  await openOther()
  await expect(page.getByRole('tablist', { name: 'Playback categories' }).getByRole('tab').last()).toHaveAccessibleName('Other settings')
  await expect(toggle).toHaveAttribute('aria-checked', 'false')
  await evidence(page, 'pd-off')

  step('pd-on: the switch shows the panel and keeps the menu open')
  await toggle.click()
  await expect(toggle).toHaveAttribute('aria-checked', 'true')
  await expect(panel).toBeVisible()
  await expect(value('Player', 'Engine')).toHaveText(/^HLS\.js \d|^Browser$/)
  await expect(value('Source file', 'Resolution')).toHaveText('640 × 360')
  await expect(value('Source file', 'Video')).toHaveText('H.264')
  await expect(value('Stream', 'Video')).toHaveText(/^H\.264 · (Direct play|Direct stream|Transcoding)/) // trackNote.ts: direct, remux, transcode
  await evidence(page, 'pd-on')

  step('pd-stays: the panel stays when the controls hide, its numbers change, and it is clear of the seek bar')
  await page.keyboard.press('Escape')
  const total = async () => Number((await value('Player', 'Dropped frames').textContent()).split(' of ')[1])
  const before = await total()
  await expect.poll(total, { timeout: 10_000 }).toBeGreaterThan(before)
  const box = await panel.boundingBox()
  const bar = await player.locator('.pl-foot').boundingBox()
  expect(box.y + box.height, 'above the bottom controls').toBeLessThanOrEqual(bar.y)
  await expect(player).not.toHaveAttribute('data-up', /.*/, { timeout: 10_000 })
  await expect(panel).toBeVisible()
  await evidence(page, 'pd-stays')

  step('pd-reload: the choice is kept on this device')
  await page.reload()
  await started()
  await expect(panel).toBeVisible()

  step('pd-close: the X turns the setting off, and the player keys still work')
  await panel.getByRole('button', { name: 'Close debug info' }).click()
  await expect(panel).toHaveCount(0)
  await page.keyboard.press('v')
  await expect(page.getByRole('dialog', { name: 'Playback settings' })).toBeVisible()
  await page.getByRole('tab', { name: 'Other settings' }).click()
  await expect(toggle).toHaveAttribute('aria-checked', 'false')
}
