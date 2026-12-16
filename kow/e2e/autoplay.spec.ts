// Chrome's default: media may not start without a click on the page. The room still has to end up in sync.
import { expect, test } from './fixtures'
import { diffs, median } from './support/measure'
import { reveal, roomOfTwo } from './support/watchTogether'
import { maxMedianMs, playAndMeasure } from './support/sync'

test.use({ autoplay: 'blocked' })

test('blocked autoplay: the guest plays in sync, after one tap if the browser asks for it', async ({ peer, movie }, info) => {
  test.skip(info.project.name !== 'chromium', 'Chrome autoplay policy')
  const host = await peer()
  const guest = await peer()
  await roomOfTwo(host, guest, movie)
  let result = await playAndMeasure(host, guest, info)

  const tap = guest.page.getByRole('button', { name: /^Tap to (unmute|sync)/ })
  if (await tap.count()) {
    await reveal(guest.page)
    await tap.click()
    await guest.page.waitForTimeout(1000)
    result = await playAndMeasure(host, guest, info)
  }
  expect(median(diffs(result.samples)), 'median |host - guest| in ms, after the tap if there was one').toBeLessThanOrEqual(maxMedianMs(guest.page))
  await expect(tap).toHaveCount(0)
})
