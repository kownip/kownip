// The test fixtures: a signed-in admin, and `peer()` for a new person in their own browser context.
import { test as base, type Browser, type BrowserContext } from '@playwright/test'
import { Admin, type Movie } from './support/api'
import { servers } from './support/env'
import { HIDDEN_TAB, MUTE_MEDIA, RECORD_EVENTS } from './support/measure'
import { signIn, type Peer } from './support/watchTogether'

const NO_AUDIO = process.env.E2E_NO_AUDIO === '1'

export type Autoplay = 'allowed' | 'blocked'

export interface PeerOptions {
  /** A 390 px wide touch screen. */
  phone?: boolean
  /** The tab is in the background (emulated). */
  hidden?: boolean
  /** Overrides the test's autoplay setting for this person. */
  autoplay?: Autoplay
}

interface Fixtures {
  /** Chromium: the page may start media without a click. `blocked` is the browser default. Firefox: the matching prefs. */
  autoplay: Autoplay
  movie: Movie
  /** Another playable movie of the same library. */
  otherMovie: Movie
  peer: (options?: PeerOptions) => Promise<Peer>
}

interface Workers { admin: Admin }

export const test = base.extend<Fixtures, Workers>({
  admin: [async ({}, use) => {
    const admin = await Admin.signIn()
    await use(admin)
    await admin.dispose()
  }, { scope: 'worker' }],

  autoplay: ['allowed', { option: true }],

  movie: async ({ admin }, use) => { await use(await admin.movie()) },
  otherMovie: async ({ admin, movie }, use) => { await use(await admin.otherMovie(movie)) },

  peer: async ({ playwright, browserName, launchOptions, admin, autoplay }, use) => {
    const browserType = playwright[browserName]
    const browsers = new Map<Autoplay, Browser>()
    const contexts: BrowserContext[] = []
    const launch = async (mode: Autoplay): Promise<Browser> => {
      const known = browsers.get(mode)
      if (known) return known
      const allowed = mode === 'allowed'
      const browser = await browserType.launch({
        ...launchOptions,
        // E2E_NO_AUDIO=1 adds --disable-audio-output (a null sink). Off by default: it hides the audio warm-up. Use it
        // when the machine's audio output is hung, which freezes Chrome's media clock.
        args: [...(launchOptions.args ?? []), ...(browserType.name() === 'chromium'
          ? ['--mute-audio', ...(NO_AUDIO ? ['--disable-audio-output'] : []), `--autoplay-policy=${allowed ? 'no-user-gesture-required' : 'document-user-activation-required'}`] : [])],
        firefoxUserPrefs: browserType.name() === 'firefox'
          ? { 'media.autoplay.default': allowed ? 0 : 5, 'media.autoplay.blocking_policy': allowed ? 0 : 2, 'media.volume_scale': '0.0' }
          : undefined,
      })
      browsers.set(mode, browser)
      return browser
    }
    await use(async (options = {}) => {
      const [user] = await admin.createUsers(1, options.phone ? 'ph' : 'u')
      const browser = await launch(options.autoplay ?? autoplay)
      const context = await browser.newContext(options.phone
        ? { viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: browserType.name() !== 'firefox' }
        : { viewport: { width: 1280, height: 800 } })
      contexts.push(context)
      await context.addInitScript(RECORD_EVENTS)
      if (browserName === 'firefox' && NO_AUDIO) await context.addInitScript(MUTE_MEDIA)
      if (options.hidden) await context.addInitScript(HIDDEN_TAB)
      await signIn(context, user!)
      return { user: user!, context, page: await context.newPage() }
    })
    // End the rooms (only a host can), so the next test's room list holds nothing else.
    for (const c of contexts) {
      const cur = await c.request.get(`${servers().mossUrl}/api/v1/watch-together/rooms/current`).catch(() => null)
      if (cur?.ok()) await c.request.delete(`${servers().mossUrl}/api/v1/watch-together/rooms/${((await cur.json()) as { id: string }).id}`).catch(() => null)
    }
    for (const c of contexts) await c.close().catch(() => {})
    for (const b of browsers.values()) await b.close().catch(() => {})
  },
})

export { expect } from '@playwright/test'
export { servers }
