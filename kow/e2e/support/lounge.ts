// Actions a person does in Lounge Rooms: sign in, start a room, join it, use the player.
import { expect, type BrowserContext, type Page } from '@playwright/test'
import type { Movie, TestUser } from './api'
import { servers } from './env'
import { readPosition } from './measure'

export interface Peer {
  user: TestUser
  context: BrowserContext
  page: Page
}

/** The app's address with a hash route, e.g. appUrl('/title/42'). */
export const appUrl = (route = '/') => `${servers().appUrl}/app/#${route}`

/** Signs in through the API: the cookie lands in the browser context, as a login form would leave it. */
export async function signIn(context: BrowserContext, user: TestUser): Promise<void> {
  const res = await context.request.post(`${servers().appUrl}/api/v1/auth/login`, { data: { username: user.username, password: user.password } })
  expect(res.ok(), `sign-in as ${user.username}`).toBeTruthy()
}

/** The player's controls hide until the pointer moves. */
export async function reveal(page: Page): Promise<void> {
  for (let i = 0; i < 4; i++) {
    await page.mouse.move(500 + i * 40, 400 + i * 10)
    await page.waitForTimeout(100)
  }
}

export async function press(page: Page, name: string): Promise<void> {
  await reveal(page)
  await page.getByRole('button', { name, exact: true }).click()
}

/** The host starts a room from the title page. Returns the room's id and join code. */
export async function startRoom(host: Peer, movie: Movie): Promise<{ id: string; code: string }> {
  const { page } = host
  await page.goto(appUrl(`/title/${movie.id}`))
  await page.getByLabel('Start a Lounge Room').first().click()
  await page.getByRole('button', { name: 'Start room' }).click()
  await waitForPlayer(page)
  const res = await host.context.request.get(`${servers().appUrl}/api/v1/lounges/current`)
  expect(res.ok()).toBeTruthy()
  const room = (await res.json()) as { id: string; code: string }
  return { id: room.id, code: room.code }
}

export async function waitForPlayer(page: Page): Promise<void> {
  await expect.poll(() => readPosition(page).then((r) => r !== null), { timeout: 30_000, message: 'the player opens' }).toBe(true)
  await expect(page.locator('.pl[data-failed]'), 'the player reports a playback error').toHaveCount(0, { timeout: 4000 })
}

/** The clock needs about five pings before the driver sends ready; measure after this. */
export const CLOCK_SETTLE_MS = 9000

/** The guest opens the room's link and presses "Join room". The player opens on its own. */
export async function joinByCode(guest: Peer, code: string): Promise<void> {
  await guest.page.goto(appUrl(`/lounge/${code}`))
  await guest.page.getByRole('button', { name: 'Join room' }).click()
  await waitForPlayer(guest.page)
}

/** The guest picks the room from the Lounge Rooms list on the home page. */
export async function joinFromList(guest: Peer, host: Peer): Promise<void> {
  const { page } = guest
  await page.goto(appUrl('/'))
  await page.getByRole('button', { name: /^Lounge Rooms?/ }).first().click()
  await page.locator('.lg-room').filter({ hasText: host.user.username }).click()
  await waitForPlayer(page)
}

/** The names in the player's member strip. */
export async function strip(page: Page): Promise<string[]> {
  return page.locator('.pl-members li').evaluateAll((els) => els.map((e) => (e as HTMLElement).title))
}

export async function openWidget(page: Page): Promise<void> {
  await reveal(page)
  await page.getByRole('button', { name: /^Lounge Room/ }).first().click()
}

/** The host sets "Control" in the room settings. The control reads pointer gestures, so a real mouse click is used. */
export async function setControl(page: Page, who: 'Everyone' | 'Host only'): Promise<void> {
  await openWidget(page)
  await page.getByRole('button', { name: 'Settings' }).first().click()
  const settings = page.getByRole('region', { name: 'Room settings' })
  const box = await settings.getByText(who, { exact: true }).boundingBox()
  if (!box) throw new Error(`no "${who}" option`)
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2)
  await expect(settings.locator(`input[type=radio][value=${who === 'Host only' ? 'host' : 'everyone'}]`)).toBeChecked()
  await page.keyboard.press('Escape')
}

/** Presses a player button and returns the time of the click (the controls are revealed first, so that wait is not counted). */
export async function pressAt(page: Page, name: string): Promise<number> {
  await reveal(page)
  const at = Date.now()
  // Inside the player: a title page behind a corner player has a Play button of its own.
  await page.locator('.pl').getByRole('button', { name, exact: true }).click()
  return at
}

/** A host and a guest in one room, both with the player open and the clocks settled. */
export async function roomOfTwo(host: Peer, guest: Peer, movie: Movie): Promise<{ id: string; code: string }> {
  const room = await startRoom(host, movie)
  await joinByCode(guest, room.code)
  await expect.poll(() => strip(host.page), { message: 'the host sees both members' }).toHaveLength(2)
  await host.page.waitForTimeout(CLOCK_SETTLE_MS)
  return room
}

/** Click on the seek bar at `fraction` of its width. */
export async function seekTo(page: Page, fraction: number): Promise<void> {
  await reveal(page)
  const box = await page.locator('.pl-track').boundingBox()
  if (!box) throw new Error('no seek bar')
  await page.mouse.click(box.x + box.width * fraction, box.y + box.height / 2)
}
