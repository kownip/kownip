// Presence: a device that does not show the room's player says `away`, and the room does not wait for it. The host's
// Stop clears the title for everyone (`clear_item`). A new title reaches a guest with no player as a join notice.
import type { Page } from '@playwright/test'
import { expect, servers, test } from './fixtures'
import { diffMs, readPair, readPosition } from './support/measure'
import { appUrl, pressAt, reveal, roomOfTwo, waitForPlayer, type Peer } from './support/watchTogether'
import { maxMedianMs } from './support/sync'

/** Escape, then Enter on Close in the dialog: Stop. The player's root takes the key, so focus goes there first. */
async function escape(page: Page): Promise<void> {
  await reveal(page)
  await page.locator('.pl').focus()
  await page.keyboard.press('Escape')
  await expect(page.getByRole('button', { name: 'Close', exact: true })).toBeFocused()
  await page.keyboard.press('Enter')
  await expect(page.locator('video'), 'the player closes').toHaveCount(0)
}

/** The panel of the header pill (on a page without the full player). */
async function openPill(page: Page): Promise<void> {
  await page.locator('.wt-pill').getByRole('button', { name: /^Watch Together/ }).click()
}

/** The host plays `id` from its title page: the host's Play sets the room's title. The page's own Play, not the Play
    button of the corner player (which is outside `main`). */
async function hostPlays(host: Peer, id: string): Promise<void> {
  await host.page.goto(appUrl(`/title/${id}`))
  await host.page.getByRole('main').getByRole('button', { name: /^Play/ }).first().click()
  await expect.poll(async () => {
    const res = await host.context.request.get(`${servers().appUrl}/api/v1/watch-together/rooms/current`)
    return ((await res.json()) as { item?: { id: string } }).item?.id
  }, { message: "the room's title changes" }).toBe(id)
}

/** The guest, on Home, sees the join notice for the new title. */
const notice = (guest: Peer) => guest.page.getByRole('region', { name: 'Room', exact: true })

test('the host presses Escape: the guest player closes and the panel says who stopped the video', async ({ peer, movie }) => {
  const host = await peer()
  const guest = await peer()
  await roomOfTwo(host, guest, movie)
  await escape(host.page)
  await expect(guest.page.locator('video'), "the guest's player closes").toHaveCount(0, { timeout: 10_000 })
  await openPill(guest.page)
  await expect(guest.page.getByText(`${host.user.username} stopped the video`)).toBeVisible()
  await expect(guest.page.getByText('No title yet')).toBeVisible()
  await openPill(host.page)
  await expect(host.page.getByText('Play any title to watch it here.')).toBeVisible()
})

test('the host plays another title: the guest on Home gets the notice, joins, and is in sync within 5 s', async ({ peer, movie, otherMovie }) => {
  test.setTimeout(150_000)
  const host = await peer()
  const guest = await peer()
  await roomOfTwo(host, guest, movie)
  await escape(guest.page) // the guest leaves the player: away
  await hostPlays(host, otherMovie.id)
  await waitForPlayer(host.page)
  await expect(notice(guest)).toContainText(`${host.user.username} started`)
  await expect(guest.page.locator('video'), 'no player opens by itself').toHaveCount(0)

  const joinedAt = Date.now()
  await notice(guest).getByRole('button', { name: 'Join' }).click()
  await host.page.goto(appUrl(`/watch/${otherMovie.id}`)) // the host's player is in the corner on the title page
  await pressAt(host.page, 'Play')
  await expect.poll(async () => {
    const [a, b] = await readPair(host.page, guest.page)
    return !!a && !!b && !a.paused && !b.paused ? diffMs(a, b) : null
  }, { timeout: 5000, intervals: [100], message: 'the guest is within 100 ms of the host' }).toBeLessThanOrEqual(100)
  console.log(`  in sync ${Date.now() - joinedAt} ms after Join`)
  expect(Date.now() - joinedAt).toBeLessThanOrEqual(5500)

  // It stays there: the median over 10 s is within the sync limit.
  const d: number[] = []
  for (let i = 0; i < 20; i++) {
    const v = diffMs(...(await readPair(host.page, guest.page)))
    if (v !== null) d.push(v)
    await host.page.waitForTimeout(500)
  }
  d.sort((x, y) => x - y)
  const median = d[Math.floor(d.length / 2)]!
  console.log(`  after Join: median ${median.toFixed(1)} ms, n=${d.length}`)
  expect(median, 'median |host - guest| in ms').toBeLessThanOrEqual(maxMedianMs(guest.page))
})

test('a guest who presses Not now never holds up the host', async ({ peer, movie, otherMovie }) => {
  const host = await peer()
  const guest = await peer()
  await roomOfTwo(host, guest, movie)
  await escape(guest.page)
  await hostPlays(host, otherMovie.id)
  await waitForPlayer(host.page)
  await notice(guest).getByRole('button', { name: 'Not now' }).click()
  await expect(notice(guest)).toHaveCount(0)
  await expect(guest.page.locator('.wt-pill').getByRole('button', { name: 'Join' }), 'the pill keeps a Join button').toBeVisible()

  await host.page.goto(appUrl(`/watch/${otherMovie.id}`))
  await waitForPlayer(host.page)
  const at = await pressAt(host.page, 'Play')
  await expect.poll(async () => (await readPosition(host.page))?.paused, { timeout: 2000, intervals: [100], message: 'the host plays at once' }).toBe(false)
  console.log(`  host playing ${Date.now() - at} ms after Play`)
  // For 4 s the room never waits for the guest, and the host keeps up with the room. The driver may re-land the host
  // once to correct its start (a pause and a seek forward); that is noted, not failed on.
  const start = (await readPosition(host.page))!.pos
  const waiting = host.page.getByText(/^Waiting for/)
  for (let i = 0; i < 8; i++) {
    await expect(waiting).toHaveCount(0)
    await host.page.waitForTimeout(500)
  }
  const now = (await readPosition(host.page))!
  expect(now.pos - start, 'the host moved on with the room, ms').toBeGreaterThan(3000)
  const ev = await host.page.evaluate<Array<[number, string]>>('window.__ev')
  const relands = ev.filter((e) => e[0] > at + 1500 && e[1] === 'pause').map((e) => e[0] - at)
  if (relands.length) test.info().annotations.push({ type: 're-land', description: `host paused at ${relands.join(', ')} ms after Play` })
  await expect(guest.page.locator('video')).toHaveCount(0)
})

test('the guest presses Escape, the host seeks, and the host plays again in under 1 s', async ({ peer, movie }) => {
  const host = await peer()
  const guest = await peer()
  await roomOfTwo(host, guest, movie)
  await pressAt(host.page, 'Play')
  await expect.poll(async () => (await readPosition(guest.page))?.paused, { timeout: 10_000 }).toBe(false)
  await host.page.waitForTimeout(2000)
  await escape(guest.page)
  await host.page.waitForTimeout(1000)

  const before = (await readPosition(host.page))!
  // The click on the seek bar, timed at the click (not at the pointer moves that reveal the controls first).
  await reveal(host.page)
  const box = (await host.page.locator('.pl-track').boundingBox())!
  const seekAt = Date.now()
  await host.page.mouse.click(box.x + box.width * 0.5, box.y + box.height / 2)
  const target = before.duration * 500 // ms: half of the duration (seconds)
  let playingAt = 0
  await expect.poll(async () => {
    const r = await readPosition(host.page)
    if (r && !r.paused && Math.abs(r.pos - target) < 5000) { playingAt ||= Date.now(); return true }
    return false
  }, { timeout: 5000, intervals: [50], message: 'the host plays at the new place' }).toBe(true)
  // Playing means moving: read again and check the position went forward.
  const first = (await readPosition(host.page))!
  await host.page.waitForTimeout(500)
  const later = (await readPosition(host.page))!
  expect(later.pos - first.pos, 'the host moves after the seek, ms').toBeGreaterThan(200)
  console.log(`  host playing ${playingAt - seekAt} ms after the seek`)
  expect(playingAt - seekAt, 'ms from the seek to playing').toBeLessThan(1000)
})

test("the host's panel marks a guest whose player is closed as Idle", async ({ peer, movie }) => {
  const host = await peer()
  const guest = await peer()
  await roomOfTwo(host, guest, movie)
  await escape(guest.page)
  await reveal(host.page)
  await host.page.locator('.pl').getByRole('button', { name: /^Watch Together/ }).click()
  const row = host.page.locator('.wt-member').filter({ hasText: guest.user.username })
  await expect(row).toContainText('Idle')
  await expect(row.locator('.wt-dot')).toHaveAttribute('data-dot', 'quiet')
})
