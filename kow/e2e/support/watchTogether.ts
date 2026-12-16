// Actions a person does in Watch Together: sign in, start a room, join it, use the player.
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
  // A room starts from the Watch Together dropdown with no title; the host's Play on the title gives it one.
  await page.goto(appUrl(`/title/${movie.id}`))
  await openWidget(page)
  await page.getByRole('button', { name: 'Start a room' }).click()
  await page.getByRole('button', { name: 'Start room' }).click()
  await expect(page.getByRole('button', { name: /^Watch Together, / }).first()).toBeVisible()
  await page.keyboard.press('Escape')
  await page.getByRole('button', { name: /^Play/ }).first().click()
  await waitForPlayer(page)
  const res = await host.context.request.get(`${servers().appUrl}/api/v1/watch-together/rooms/current`)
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
  await guest.page.goto(appUrl(`/watch-together/${code}`))
  await guest.page.getByRole('button', { name: 'Join room' }).click()
  await waitForPlayer(guest.page)
}

/** The guest picks the room from the Watch Together list on the home page. */
export async function joinFromList(guest: Peer, host: Peer): Promise<void> {
  const { page } = guest
  await page.goto(appUrl('/'))
  await page.getByRole('button', { name: /^Watch Together/ }).first().click()
  await page.locator('.wt-room').filter({ hasText: host.user.username }).click()
  await waitForPlayer(page)
}

/** The names in the player's member strip. */
export async function strip(page: Page): Promise<string[]> {
  return page.locator('.pl-members li').evaluateAll((els) => els.map((e) => (e as HTMLElement).title))
}

export async function openWidget(page: Page): Promise<void> {
  await reveal(page)
  await page.getByRole('button', { name: /^Watch Together/ }).first().click()
}

/** The host sets "Who Controls Playback" in the room settings: a value row that opens a menu of the choices. */
export async function setControl(page: Page, who: 'Everyone' | 'Host only'): Promise<void> {
  await openWidget(page)
  await page.getByRole('button', { name: 'Settings' }).first().click()
  const settings = page.getByRole('region', { name: 'Room Settings' })
  await settings.getByRole('button', { name: /^Who Controls Playback: / }).click()
  await page.getByRole('menuitemradio', { name: who }).click()
  await expect(settings.getByRole('button', { name: `Who Controls Playback: ${who}` })).toBeVisible()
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

/** Gives up the signed-in user's room, if any (moss has no REST call for it: the socket's `leave`). The data copy can hold
    a room the admin is a member of, and a member's page enters its room by itself. */
export async function leaveCurrentRoom(page: Page): Promise<void> {
  const current = () => page.context().request.get(`${servers().appUrl}/api/v1/watch-together/rooms/current`)
  const frames: string[] = []
  for (let attempt = 0; attempt < 4; attempt++) {
    const res = await current()
    if (!res.ok()) return
    const { id } = (await res.json()) as { id: string }
    if (!page.url().startsWith(servers().appUrl)) await page.goto(`${servers().appUrl}/app/config.json`)
    // `leave`, then `end` for a host (a plain member gets not_allowed for `end`, which does no harm).
    frames.push(...await page.evaluate(async (roomId) => {
      const ws = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/v1/watch-together/rooms/${encodeURIComponent(roomId)}/ws`)
      const got: string[] = []
      await new Promise<void>((done) => {
        ws.onopen = () => ws.send(JSON.stringify({ t: 'hello', device_id: 'e2e-cleanup', caps: { rate: false }, engine: 'native' }))
        ws.onmessage = (e) => {
          got.push(String(e.data).slice(0, 120))
          if (got.length === 1) { ws.send(JSON.stringify({ t: 'leave' })); ws.send(JSON.stringify({ t: 'end' })) }
        }
        ws.onclose = () => done()
        ws.onerror = () => done()
        setTimeout(() => { ws.close(); done() }, 3000)
      })
      return got
    }, id))
    try {
      await expect.poll(async () => (await current()).status(), { timeout: 5000 }).toBe(404)
      return
    } catch { /* try again */ }
  }
  throw new Error(`the user is still in a room (frames: ${frames.join(' | ')})`)
}
