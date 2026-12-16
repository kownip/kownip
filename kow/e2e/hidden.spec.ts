// A guest whose tab is in the background still follows the room. (Playwright tabs always report visible, so the
// hidden document is emulated: visibilityState "hidden", no animation frames and no video frame callbacks.)
import { expect, test } from './fixtures'
import { roomOfTwo } from './support/watchTogether'
import { expectInSync, noteRelands, playAndMeasure } from './support/sync'

test('a hidden guest tab stays in sync', async ({ peer, movie }, info) => {
  const host = await peer()
  const guest = await peer({ hidden: true })
  expect(await guest.page.evaluate(() => document.visibilityState)).toBe('hidden')
  await roomOfTwo(host, guest, movie)
  const result = await playAndMeasure(host, guest, info)
  await expectInSync(host, guest, result)
  await noteRelands(host, guest, result, info)
})
