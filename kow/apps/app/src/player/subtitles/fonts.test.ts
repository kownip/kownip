import { afterEach, expect, test, vi } from 'vitest'
import { streamAttachmentFonts } from './fonts'

const font = (n: number) => new Uint8Array([0x00, 0x01, 0x00, 0x00, n])

afterEach(() => { vi.restoreAllMocks() })

/** The server holds `count` font attachments; each answer waits until the test lets it go. */
function serve(count: number, { notFont = -1 } = {}) {
  const pending = new Map<number, () => void>()
  let running = 0
  let most = 0
  const asked: number[] = []
  vi.spyOn(globalThis, 'fetch').mockImplementation((input) => {
    const n = Number(/attachment-(\d+)$/.exec(String(input))![1])
    asked.push(n)
    running++
    most = Math.max(most, running)
    return new Promise((resolve) => {
      pending.set(n, () => {
        running--
        pending.delete(n)
        if (n >= count) resolve(new Response('', { status: 404 }))
        else resolve(new Response(n === notFont ? new Uint8Array([1, 2, 3, 4]) : font(n)))
      })
    })
  })
  const release = async (n: number) => {
    await vi.waitFor(() => expect(pending.has(n)).toBe(true))
    pending.get(n)!()
  }
  return { release, asked, most: () => most }
}

test('skips an attachment that is not a font', async () => {
  const server = serve(2, { notFont: 0 })
  const got: number[] = []
  const done = streamAttachmentFonts('/v', new AbortController().signal, (f) => got.push(f[4]!))
  for (const n of [0, 1, 2, 3]) await server.release(n)
  await done
  expect(got).toEqual([1])
})
