import { expect, test } from './fixtures'
import { servers } from './support/env'
import { appUrl, CLOCK_SETTLE_MS, strip, waitForPlayer } from './support/lounge'
import { readPosition } from './support/measure'
import { expectInSync, playAndMeasure } from './support/sync'

// A room starts from the navbar with no title. The host chooses the title on a title page, then changes it mid-play.
test('a room without a title: the host chooses one, plays, then changes it, and both players follow', async ({ peer, movie, otherMovie }, info) => {
  const host = await peer()
  const guest = await peer()

  // The host starts a room from the navbar widget: no title, so no player.
  await host.page.goto(appUrl('/'))
  await host.page.getByRole('button', { name: /^Lounge Rooms?/ }).first().click()
  await host.page.getByRole('button', { name: 'Start a Lounge Room' }).click()
  await host.page.getByRole('button', { name: 'Start room' }).click()
  const room = host.page.getByRole('region').filter({ hasText: 'No title yet' })
  await expect(room.getByText('Open a title and choose Play in Lounge Room.')).toBeVisible()
  await expect(room.getByText('Waiting for a title')).toBeVisible()
  await expect(room.getByRole('button', { name: 'Open player' })).toHaveCount(0)
  const current = await host.context.request.get(`${servers().appUrl}/api/v1/lounges/current`)
  expect(current.ok()).toBeTruthy()
  const { code } = (await current.json()) as { code: string }

  // The guest joins by code and waits: no player either.
  await guest.page.goto(appUrl(`/lounge/${code}`))
  await guest.page.getByRole('button', { name: 'Join room' }).click()
  await expect.poll(() => guest.page.getByRole('button', { name: /2 members/ }).count()).toBeGreaterThan(0)
  await expect(guest.page.locator('video')).toHaveCount(0)

  // The host opens the movie's title page and chooses it: both players open.
  await host.page.keyboard.press('Escape')
  await host.page.goto(appUrl(`/title/${movie.id}`))
  await expect(host.page.getByRole('button', { name: 'Start a Lounge Room' })).toHaveCount(0)
  await host.page.getByRole('button', { name: 'Play in Lounge Room' }).click()
  await waitForPlayer(host.page)
  await waitForPlayer(guest.page)
  await expect.poll(() => strip(host.page)).toHaveLength(2)
  await host.page.waitForTimeout(CLOCK_SETTLE_MS)

  // The host plays: both stay in sync.
  const result = await playAndMeasure(host, guest, info)
  await expectInSync(host, guest, result)

  const firstLength = (await readPosition(host.page))!.duration

  // The host changes the title while it plays: both players move to the second one.
  await host.page.goto(appUrl(`/title/${otherMovie.id}`))
  await host.page.getByRole('button', { name: 'Play in Lounge Room' }).click()
  for (const page of [host.page, guest.page]) {
    // The host's player is in the corner on the title page and swaps its stream; the guest's page is the player page.
    await expect.poll(async () => (await readPosition(page))?.duration ?? firstLength, { timeout: 30_000, message: 'the player moved to the second title' }).not.toBe(firstLength)
    await waitForPlayer(page)
  }
  const now = await host.context.request.get(`${servers().appUrl}/api/v1/lounges/current`)
  expect(((await now.json()) as { item: { id: string } }).item.id).toBe(otherMovie.id)
  await host.page.waitForTimeout(CLOCK_SETTLE_MS)
  // The host measures from the corner player, on the title page.
  const second = await playAndMeasure(host, guest, info)
  await expectInSync(host, guest, second)
})
