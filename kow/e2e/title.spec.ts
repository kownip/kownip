import { expect, test } from './fixtures'
import { servers } from './support/env'
import { appUrl, CLOCK_SETTLE_MS, press, strip, waitForPlayer } from './support/watchTogether'
import { readPosition } from './support/measure'
import { expectInSync, playAndMeasure } from './support/sync'

// A room starts from the navbar with no title. The host chooses the title on a title page, then changes it mid-play.
test('a room without a title: the host chooses one, plays, then changes it, and both players follow', async ({ peer, movie, otherMovie }, info) => {
  const host = await peer()
  const guest = await peer()

  // The host starts a room from the navbar widget: no title, so no player.
  await host.page.goto(appUrl('/'))
  await host.page.getByRole('button', { name: /^Watch Together/ }).first().click()
  await host.page.getByRole('button', { name: 'Start a room' }).click()
  await host.page.getByRole('button', { name: 'Start room' }).click()
  const room = host.page.getByRole('region').filter({ hasText: 'No title yet' })
  await expect(room.getByText('Play any title to watch it here.')).toBeVisible()
  await expect(room.getByRole('button', { name: 'Open player' })).toHaveCount(0)
  const current = await host.context.request.get(`${servers().appUrl}/api/v1/watch-together/rooms/current`)
  expect(current.ok()).toBeTruthy()
  const { code } = (await current.json()) as { code: string }

  // The guest joins by code and waits: no player either.
  await guest.page.goto(appUrl(`/watch-together/${code}`))
  await guest.page.getByRole('button', { name: 'Join room' }).click()
  await expect.poll(() => guest.page.getByRole('button', { name: /2 members/ }).count()).toBeGreaterThan(0)
  await expect(guest.page.locator('video')).toHaveCount(0)

  // The host opens the movie's title page and chooses it: the host's player opens, and the guest, who has no player
  // open, gets the join notice and joins.
  await host.page.keyboard.press('Escape')
  await host.page.goto(appUrl(`/title/${movie.id}`))
  await expect(host.page.getByRole('button', { name: 'Start a room' })).toHaveCount(0)
  await host.page.getByRole('button', { name: /^Play/ }).first().click()
  await waitForPlayer(host.page)
  await guest.page.getByRole('region', { name: 'Room', exact: true }).getByRole('button', { name: 'Join' }).click()
  await waitForPlayer(guest.page)
  await expect.poll(() => strip(host.page)).toHaveLength(2)
  await host.page.waitForTimeout(CLOCK_SETTLE_MS)

  // The host plays: both stay in sync.
  const result = await playAndMeasure(host, guest, info)
  await expectInSync(host, guest, result)

  const firstLength = (await readPosition(host.page))!.duration

  // The host changes the title while it plays: both players move to the second one.
  await host.page.goto(appUrl(`/title/${otherMovie.id}`))
  await host.page.getByRole('button', { name: /^Play/ }).first().click()
  for (const page of [host.page, guest.page]) {
    // The host's player is in the corner on the title page and swaps its stream; the guest's page is the player page.
    await expect.poll(async () => (await readPosition(page))?.duration ?? firstLength, { timeout: 30_000, message: 'the player moved to the second title' }).not.toBe(firstLength)
    await waitForPlayer(page)
  }
  const now = await host.context.request.get(`${servers().appUrl}/api/v1/watch-together/rooms/current`)
  expect(((await now.json()) as { item: { id: string } }).item.id).toBe(otherMovie.id)
  await host.page.waitForTimeout(CLOCK_SETTLE_MS)
  // The host measures from the corner player, on the title page.
  const second = await playAndMeasure(host, guest, info)
  await expectInSync(host, guest, second)
})

// Play from a title page: the host's Play goes to the room, a member's Play is their own.
test('in a room without a title, the host plays from a title page; a guest plays another title on their own', async ({ peer, movie, otherMovie }) => {
  const host = await peer()
  const guest = await peer()
  const roomItem = async () => {
    const res = await host.context.request.get(`${servers().appUrl}/api/v1/watch-together/rooms/current`)
    return (await res.json()) as { code: string; item: { id: string } | null }
  }

  await host.page.goto(appUrl('/'))
  await host.page.getByRole('button', { name: /^Watch Together/ }).first().click()
  await host.page.getByRole('button', { name: 'Start a room' }).click()
  await host.page.getByRole('button', { name: 'Start room' }).click()
  await expect(host.page.getByText('Play any title to watch it here.')).toBeVisible()
  const { code } = await roomItem()
  await guest.page.goto(appUrl(`/watch-together/${code}`))
  await guest.page.getByRole('button', { name: 'Join room' }).click()
  await expect.poll(() => guest.page.getByRole('button', { name: /2 members/ }).count()).toBeGreaterThan(0)

  // The host's primary Play on a title page sets the room's title; the host's player opens, the guest joins from the notice.
  await host.page.keyboard.press('Escape')
  await host.page.goto(appUrl(`/title/${movie.id}`))
  await host.page.getByRole('button', { name: /^Play/ }).first().click()
  await waitForPlayer(host.page)
  await guest.page.getByRole('region', { name: 'Room', exact: true }).getByRole('button', { name: 'Join' }).click()
  await waitForPlayer(guest.page)
  expect((await roomItem()).item?.id).toBe(movie.id)
  const roomLength = (await readPosition(host.page))!.duration

  // The guest opens another title and presses Play: their player is their own.
  await guest.page.goto(appUrl(`/title/${otherMovie.id}`))
  await expect(guest.page.getByRole('button', { name: /^Start a room$/ })).toHaveCount(0)
  await guest.page.getByRole('button', { name: /^Play/ }).first().click()
  await expect.poll(async () => (await readPosition(guest.page))?.duration ?? roomLength, { timeout: 30_000, message: "the guest's player moved to the other title" }).not.toBe(roomLength)
  await waitForPlayer(guest.page)
  await guest.page.getByRole('button', { name: 'Open player' }).click() // the corner player opens full
  await expect.poll(async () => (await readPosition(guest.page))?.paused, { timeout: 20_000 }).toBe(false)
  await press(guest.page, 'Pause')
  await expect.poll(async () => (await readPosition(guest.page))?.paused).toBe(true)
  await press(guest.page, 'Play')
  await expect.poll(async () => (await readPosition(guest.page))?.paused).toBe(false)

  // The room did not move: same title, and the host's player stays where the room is.
  expect((await roomItem()).item?.id).toBe(movie.id)
  const hostNow = (await readPosition(host.page))!
  expect(hostNow.duration).toBe(roomLength)
  expect(hostNow.paused).toBe(true)
  expect(hostNow.pos).toBeLessThan(1000)
})
