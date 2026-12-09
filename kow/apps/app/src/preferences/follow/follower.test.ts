import { afterEach, beforeEach, expect, test, vi } from 'vitest'
import { RECENT_SEARCHES, SCHEME, SUBTITLE_STYLE, clearRecentSearches, forgetRecentSearches, installScheme, readStored, writeStored } from '@kow/shared'
import { CARD_SIZE } from '../../cardSize'
import { PREFS, SETTINGS_ADVANCED, type Prefs } from '../../portalPrefs'
import { PINS, SEARCH_VIEW } from '../../storageKeys'
import { SWIPES, type SwipeSettings } from '../../title/swipeActions'
import { FOLLOWED } from './docs'
import { FakeMoss } from './fakeMoss'
import { PreferenceFollower } from './follower'

let moss: FakeMoss
let log: ReturnType<typeof vi.fn<(message: string, error: unknown) => void>>
let followers: PreferenceFollower[]

/** A device that signs in: the follower watches the local keys and reads every document. */
async function signIn(user = 'u1') {
  const follower = new PreferenceFollower(FOLLOWED, user, log)
  followers.push(follower)
  follower.start()
  follower.pullAll()
  await follower.idle()
  return follower
}

beforeEach(() => {
  localStorage.clear()
  document.documentElement.removeAttribute('data-scheme')
  moss = new FakeMoss()
  log = vi.fn()
  followers = []
  vi.stubGlobal('fetch', moss.fetch)
})
afterEach(() => {
  followers.forEach((f) => f.stop())
  vi.unstubAllGlobals()
})

test('what moss holds is written into the local keys, in the shapes kow stores', async () => {
  moss.docs.set('appearance', { version: 1, scheme: 'nebula', cardSize: 'x-large', keyboardHelpButton: false })
  moss.docs.set('browse', { version: 1, pinnedLibraries: ['a', 'b'], searchView: 'cards' })
  moss.docs.set('swipe-actions', { version: 1, leftShort: 'none', leftLong: 'play', rightShort: 'restart', rightLong: 'watched' })
  moss.docs.set('recent-searches', { version: 1, items: ['one', 'two'] })
  moss.docs.set('subtitle-style', { version: 1, preset: 'bold', account: { size: 6, edge: 'shadow' } })
  moss.docs.set('admin-portal', { version: 1, refreshSeconds: 60, showAdvancedSettings: true })
  await signIn()
  expect(readStored(SCHEME)).toBe('nebula')
  expect(document.documentElement.getAttribute('data-scheme')).toBe('nebula')
  expect(readStored(CARD_SIZE)).toBe('x-large')
  expect(readStored(PINS)).toEqual(['a', 'b'])
  expect(readStored(SEARCH_VIEW)).toBe('cards')
  expect(readStored(SWIPES)).toEqual({ 'left-short': 'none', 'left-long': 'play', 'right-short': 'restart', 'right-long': 'watched' })
  expect(readStored(RECENT_SEARCHES)).toEqual(['one', 'two'])
  expect(readStored(SUBTITLE_STYLE)).toEqual({ version: 1, preset: 'bold', account: { size: 6, edge: 'shadow' }, device: null })
  expect(readStored(PREFS)).toEqual({ refreshSeconds: 60 })
  expect(readStored(SETTINGS_ADVANCED)).toBe(true)
  expect(moss.puts()).toEqual([])
  expect(log).not.toHaveBeenCalled()
})

test('moss wins: a stored value differs from the local one, and the local one is replaced', async () => {
  writeStored(CARD_SIZE, 'compact')
  moss.docs.set('appearance', { version: 1, cardSize: 'large' })
  await signIn()
  expect(readStored(CARD_SIZE)).toBe('large')
  expect(moss.puts()).toEqual([])
})

test('a field that moss lacks leaves the local value, and sends nothing (only a 404 uploads)', async () => {
  writeStored(SCHEME, 'ocean')
  moss.docs.set('appearance', { version: 1, keyboardHelpButton: false })
  await signIn()
  expect(readStored(SCHEME)).toBe('ocean')
  expect(moss.puts()).toEqual([])
})

test('the subtitle style keeps the device layer when the account layer comes from moss', async () => {
  writeStored(SUBTITLE_STYLE, { version: 1, preset: 'default', account: { size: 3 }, device: { size: 9 } })
  moss.docs.set('subtitle-style', { version: 1, preset: 'bold', account: { size: 6 } })
  await signIn()
  expect(readStored(SUBTITLE_STYLE)).toEqual({ version: 1, preset: 'bold', account: { size: 6 }, device: { size: 9 } })
})

test('local values go to moss once, and only when moss answers 404 no_preference', async () => {
  writeStored(SCHEME, 'ocean')
  writeStored(CARD_SIZE, 'large')
  writeStored(PINS, ['a'])
  writeStored(RECENT_SEARCHES, ['dune'])
  await signIn()
  expect(moss.docs.get('appearance')).toEqual({ version: 1, scheme: 'ocean', cardSize: 'large' })
  expect(moss.docs.get('browse')).toEqual({ version: 1, pinnedLibraries: ['a'] })
  expect(moss.docs.get('recent-searches')).toEqual({ version: 1, items: ['dune'] })
  // Keys that this device has no value for are not made.
  expect(moss.docs.has('swipe-actions')).toBe(false)
  expect(moss.docs.has('subtitle-style')).toBe(false)
  expect(moss.docs.has('admin-portal')).toBe(false)
  expect(moss.puts()).toHaveLength(3)

  // A later sign-in on this browser does not upload again, not even when the key was cleared on moss.
  moss.docs.delete('appearance')
  followers[0]!.stop()
  await signIn()
  expect(moss.puts()).toHaveLength(3)
  expect(moss.docs.has('appearance')).toBe(false)
})

test('a document that moss has is never overwritten by the first load', async () => {
  writeStored(SCHEME, 'ocean')
  moss.docs.set('appearance', { version: 1, scheme: 'canyon' })
  await signIn()
  expect(moss.puts()).toEqual([])
  expect(moss.docs.get('appearance')).toEqual({ version: 1, scheme: 'canyon' })
})

test('an error that is not 404 no_preference uploads nothing and keeps the local value', async () => {
  writeStored(SCHEME, 'ocean')
  moss.other = () => new Response('', { status: 500 })
  const original = moss.fetch.getMockImplementation()!
  moss.fetch.mockImplementation(async (url, init) => (String(url).endsWith('/preferences/appearance') ? new Response(JSON.stringify({ error: { code: 'unknown_preference', message: 'x' } }), { status: 404 }) : original(url, init)))
  await signIn()
  expect(moss.puts('appearance')).toEqual([])
  expect(readStored(SCHEME)).toBe('ocean')
  expect(log).toHaveBeenCalledWith(expect.stringContaining('appearance'), expect.anything())
})

test('the old scheme names are sent as the new ones, and stored as the new ones', async () => {
  for (const [old, now] of [['amber', 'canyon'], ['violet', 'nebula'], ['rose', 'blossom']] as const) {
    localStorage.clear()
    moss.docs.clear()
    moss.requests.length = 0
    localStorage.setItem('kow-scheme', old)
    installScheme()
    expect(localStorage.getItem('kow-scheme')).toBe(now)
    expect(document.documentElement.getAttribute('data-scheme')).toBe(now)
    followers.forEach((f) => f.stop())
    await signIn(`u-${old}`)
    expect(moss.puts('appearance').map((r) => r.body)).toEqual([{ version: 1, scheme: now }])
  }
})

test('a scheme that moss lacks as a name is ignored', async () => {
  writeStored(SCHEME, 'ocean')
  moss.docs.set('appearance', { version: 1, scheme: 'chartreuse' })
  await signIn()
  expect(readStored(SCHEME)).toBe('ocean')
})

test('a setting changed on this device is saved into the stored document, keeping the fields of other settings', async () => {
  moss.docs.set('appearance', { version: 1, scheme: 'ocean', keyboardHelpButton: false, keyboardTipsDisabled: true })
  await signIn()
  writeStored(CARD_SIZE, 'large')
  await followers[0]!.idle()
  expect(moss.puts('appearance').map((r) => r.body)).toEqual([{ version: 1, scheme: 'ocean', keyboardHelpButton: false, keyboardTipsDisabled: true, cardSize: 'large' }])
})

test('each setting is sent as the field that moss names', async () => {
  moss.docs.set('browse', { version: 1 })
  moss.docs.set('swipe-actions', { version: 1 })
  moss.docs.set('recent-searches', { version: 1 })
  moss.docs.set('subtitle-style', { version: 1 })
  moss.docs.set('admin-portal', { version: 1 })
  await signIn()
  writeStored(PINS, ['x', 'y'])
  writeStored(SEARCH_VIEW, 'cards')
  writeStored(SWIPES, { 'left-short': 'play', 'left-long': 'none', 'right-short': 'watched', 'right-long': 'search' } satisfies SwipeSettings)
  writeStored(RECENT_SEARCHES, ['dune'])
  writeStored(PREFS, { refreshSeconds: 15 } satisfies Prefs)
  writeStored(SETTINGS_ADVANCED, true)
  writeStored(SUBTITLE_STYLE, { version: 1, preset: 'bold', account: { size: 5 }, device: { size: 8 } })
  await followers[0]!.idle()
  expect(moss.docs.get('browse')).toEqual({ version: 1, pinnedLibraries: ['x', 'y'], searchView: 'cards' })
  expect(moss.docs.get('swipe-actions')).toEqual({ version: 1, leftShort: 'play', leftLong: 'none', rightShort: 'watched', rightLong: 'search' })
  expect(moss.docs.get('recent-searches')).toEqual({ version: 1, items: ['dune'] })
  expect(moss.docs.get('admin-portal')).toEqual({ version: 1, refreshSeconds: 15, showAdvancedSettings: true })
  // The device layer is not sent: the stored document has the preset and the account layer only.
  expect(moss.docs.get('subtitle-style')).toEqual({ version: 1, preset: 'bold', account: { size: 5 } })
})

test('the settings of the device are never sent, and no other key is written', async () => {
  writeStored(SUBTITLE_STYLE, { version: 1, preset: 'default', account: {}, device: null })
  moss.docs.set('subtitle-style', { version: 1, preset: 'default', account: {} })
  await signIn()
  localStorage.setItem('kow-look', JSON.stringify({ theme: 'dark', reduceTransparency: true }))
  for (const [key, value] of [['kow-look', '{}'], ['kow.rail', '1'], ['kow.libraries.pane', '300'], ['kow.tip.slash', '1'], ['kow.keyboardTip.seen.u1', '1'],
    ['kownip.lounge.prefs', '{}'], ['kow.lounge.device', 'd1'], ['kow.home.copy:s:u1', '{}'], ['kow.jobs.table', '{}']] as const) {
    localStorage.setItem(key, value)
    window.dispatchEvent(new StorageEvent('storage', { key }))
  }
  writeStored(SUBTITLE_STYLE, { version: 1, preset: 'default', account: {}, device: { size: 8 } })
  await followers[0]!.idle()
  // Only the device layer changed, so nothing moss holds changed.
  expect(moss.puts()).toEqual([])
  for (const request of moss.requests) expect(['appearance', 'browse', 'swipe-actions', 'recent-searches', 'subtitle-style', 'admin-portal']).toContain(request.key)
})

test('a value moss refuses keeps the local value, is logged, and does not stop later saves', async () => {
  moss.docs.set('appearance', { version: 1 })
  await signIn()
  moss.refuse.set('appearance', 400)
  writeStored(CARD_SIZE, 'large')
  await followers[0]!.idle()
  expect(readStored(CARD_SIZE)).toBe('large')
  expect(log).toHaveBeenCalledWith(expect.stringContaining('refused the preference appearance'), expect.anything())
  moss.refuse.delete('appearance')
  writeStored(SCHEME, 'ocean')
  await followers[0]!.idle()
  // The refused field is not sent again: a refusal is a bug of this client, and the value stays on this device.
  expect(moss.docs.get('appearance')).toEqual({ version: 1, scheme: 'ocean' })
  expect(readStored(CARD_SIZE)).toBe('large')
})

test('a refused first upload keeps the local value, is logged, and is tried again at the next sign-in', async () => {
  writeStored(CARD_SIZE, 'large')
  moss.refuse.set('appearance', 400)
  await signIn()
  expect(readStored(CARD_SIZE)).toBe('large')
  expect(log).toHaveBeenCalledWith(expect.stringContaining('appearance'), expect.anything())
  moss.refuse.delete('appearance')
  followers[0]!.stop()
  await signIn()
  expect(moss.docs.get('appearance')).toEqual({ version: 1, cardSize: 'large' })
})

test('the limits: at most 100 pins of valid ids, at most 20 searches of 200 characters, none blank', async () => {
  moss.docs.set('browse', { version: 1 })
  moss.docs.set('recent-searches', { version: 1 })
  await signIn()
  writeStored(PINS, [...Array.from({ length: 120 }, (_, i) => `lib-${i}`), 'has space'])
  writeStored(RECENT_SEARCHES, ['  ', 'x'.repeat(201), 'ok'])
  await followers[0]!.idle()
  expect(log).not.toHaveBeenCalled()
  const pins = (moss.docs.get('browse') as { pinnedLibraries: string[] }).pinnedLibraries
  expect(pins).toHaveLength(100)
  expect(pins).not.toContain('has space')
  expect(moss.docs.get('recent-searches')).toEqual({ version: 1, items: ['ok'] })
})

test('a clear of the recent searches follows the user as an empty list', async () => {
  moss.docs.set('recent-searches', { version: 1, items: ['a'] })
  await signIn()
  expect(readStored(RECENT_SEARCHES)).toEqual(['a'])
  clearRecentSearches()
  await followers[0]!.idle()
  expect(moss.docs.get('recent-searches')).toEqual({ version: 1, items: [] })
})

test('what another device saved is read when its key is named, and nothing else is read', async () => {
  moss.docs.set('appearance', { version: 1, scheme: 'ocean' })
  const follower = await signIn()
  moss.requests.length = 0
  moss.docs.set('appearance', { version: 1, scheme: 'blossom' })
  follower.changed(['appearance', 'playback', 'item-subtitle-7'])
  await follower.idle()
  expect(moss.requests.map((r) => `${r.method} ${r.key}`)).toEqual(['GET appearance'])
  expect(readStored(SCHEME)).toBe('blossom')
  expect(document.documentElement.getAttribute('data-scheme')).toBe('blossom')
  // The value that came from moss is not written back.
  expect(moss.puts()).toEqual([])
})

test('a reset reads every document; the first one after connecting skips what was read since', async () => {
  const follower = new PreferenceFollower(FOLLOWED, 'u1', log)
  followers.push(follower)
  follower.start()
  follower.connecting()
  follower.pullAll()
  await follower.idle()
  moss.requests.length = 0
  follower.reset('connected')
  await follower.idle()
  expect(moss.gets()).toEqual([])
  follower.reset('overflow')
  await follower.idle()
  expect(moss.gets().map((r) => r.key).sort()).toEqual(['admin-portal', 'appearance', 'browse', 'recent-searches', 'subtitle-style', 'swipe-actions'])
  moss.requests.length = 0
  // A reconnect: the pulls before it are older than the new socket.
  follower.connecting()
  follower.reset('connected')
  await follower.idle()
  expect(moss.gets()).toHaveLength(6)
})

test('a change made while moss was answering is not replaced by the older answer', async () => {
  moss.docs.set('appearance', { version: 1, cardSize: 'compact' })
  moss.holdReads()
  const follower = new PreferenceFollower(FOLLOWED, 'u1', log)
  followers.push(follower)
  follower.start()
  follower.changed(['appearance'])
  await vi.waitFor(() => expect(moss.gets('appearance')).toHaveLength(1))
  writeStored(CARD_SIZE, 'x-large')
  moss.release()
  await follower.idle()
  expect(readStored(CARD_SIZE)).toBe('x-large')
  expect(moss.docs.get('appearance')).toEqual({ version: 1, cardSize: 'x-large' })
})

test('a read that fails keeps the local values and is logged', async () => {
  writeStored(CARD_SIZE, 'large')
  moss.fetch.mockImplementation(async () => new Response('', { status: 503 }))
  await signIn()
  expect(readStored(CARD_SIZE)).toBe('large')
  expect(log).toHaveBeenCalled()
})

test('signing out drops the recent searches from this browser and does not clear them on moss', async () => {
  moss.docs.set('recent-searches', { version: 1, items: ['a'] })
  await signIn()
  forgetRecentSearches()
  await followers[0]!.idle()
  expect(localStorage.getItem('kow.recentSearches')).toBeNull()
  expect(moss.puts()).toEqual([])
  expect(moss.docs.get('recent-searches')).toEqual({ version: 1, items: ['a'] })
})
