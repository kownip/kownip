import { expect, test } from './fixtures'
import { roomOfTwo, strip, waitForPlayer } from './support/lounge'

test('after a reload the resume card brings the guest back into the room', async ({ peer, movie }) => {
  const host = await peer()
  const guest = await peer()
  await roomOfTwo(host, guest, movie)

  await guest.page.reload()
  const card = guest.page.getByRole('region', { name: 'Resume Lounge Room' })
  await expect(card).toBeVisible()
  await expect(card).toContainText(movie.title)
  // Nothing sits over the button: a real click reaches it.
  await card.getByRole('button', { name: 'Resume', exact: true }).click()
  await waitForPlayer(guest.page)
  await expect(card).toBeHidden()
  await expect.poll(() => strip(host.page)).toHaveLength(2)
  await expect.poll(() => strip(guest.page)).toHaveLength(2)
})
