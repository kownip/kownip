import type { Request, Route } from '@playwright/test'
import { expect, test } from './fixtures'
import type { Movie } from './support/api'
import { servers } from './support/env'
import { appUrl, press, seekTo, waitForPlayer, type Peer } from './support/watchTogether'

// Where Continue Watching resumes after a seek. The position is read back from moss, as another device would read it.

const isSave = (r: Request) => r.method() === 'PUT' && r.url().endsWith('/progress')

async function play({ page }: Peer, movie: Movie): Promise<void> {
  await page.goto(appUrl(`/title/${movie.id}`))
  await page.getByRole('button', { name: /^Play/ }).first().click()
  await waitForPlayer(page)
  await expect.poll(() => position(page), { message: 'the movie plays' }).toBeGreaterThan(1)
}

const position = (page: Peer['page']) => page.evaluate(() => document.querySelector('video')?.currentTime ?? 0)

/** The stored position in seconds. */
async function stored({ context }: Peer, movie: Movie): Promise<number> {
  const res = await context.request.get(`${servers().appUrl}/api/v1/items/${movie.id}/progress`)
  return res.ok() ? ((await res.json()) as { position_ms: number }).position_ms / 1000 : 0
}

/** Seeks to the middle and returns the new position in seconds. */
async function seekToMiddle(page: Peer['page'], movie: Movie): Promise<number> {
  await seekTo(page, 0.5)
  await expect.poll(() => position(page), { message: 'the player moved' }).toBeGreaterThan(movie.durationS * 0.4)
  return position(page)
}

test('a seek right before the page goes away is kept', async ({ peer, movie }) => {
  const viewer = await peer()
  await play(viewer, movie)
  await viewer.page.waitForResponse((r) => isSave(r.request()), { timeout: 20_000 })

  const at = await seekToMiddle(viewer.page, movie)
  await viewer.page.goto('about:blank')
  await expect.poll(() => stored(viewer, movie), { timeout: 5000 }).toBeGreaterThan(at - 2)
})

test('a seek while paused is saved without leaving the player', async ({ peer, movie }) => {
  const viewer = await peer()
  await play(viewer, movie)
  const saved = viewer.page.waitForResponse((r) => isSave(r.request()))
  await press(viewer.page, 'Pause')
  await saved

  const at = await seekToMiddle(viewer.page, movie)
  await expect.poll(() => stored(viewer, movie), { timeout: 5000 }).toBeGreaterThan(at - 2)
})

test('a save that arrives late does not replace a newer one', async ({ peer, movie }) => {
  const viewer = await peer()
  const { page } = viewer
  let late: Route | undefined
  await page.route((url) => url.pathname.endsWith('/progress'), async (route) => {
    if (!late && isSave(route.request())) late = route
    else await route.continue()
  })
  await play(viewer, movie)
  await expect.poll(() => !!late, { timeout: 20_000, message: 'the first save is on its way' }).toBe(true)

  const at = await seekToMiddle(page, movie)
  const saved = page.waitForResponse((r) => isSave(r.request()))
  await press(page, 'Pause')
  await saved
  await expect.poll(() => stored(viewer, movie)).toBeGreaterThan(at - 2)

  const arrived = page.waitForResponse((r) => r.request() === late!.request())
  await late!.continue()
  expect((await arrived).ok()).toBe(true)
  expect(await stored(viewer, movie)).toBeGreaterThan(at - 2)
})

test('a seek back to the very start is saved', async ({ peer, movie }) => {
  const viewer = await peer()
  await play(viewer, movie)
  const saved = viewer.page.waitForResponse((r) => isSave(r.request()))
  await press(viewer.page, 'Pause')
  await saved
  expect(await stored(viewer, movie)).toBeGreaterThan(1)

  await viewer.page.evaluate(() => { document.querySelector('video')!.currentTime = 0 })
  await expect.poll(() => stored(viewer, movie), { timeout: 5000 }).toBe(0)
})
