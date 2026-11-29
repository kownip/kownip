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

test('fetches the attachments two at a time and hands each font over as it arrives', async () => {
  const server = serve(3)
  const got: number[] = []
  const done = streamAttachmentFonts('/v', new AbortController().signal, (f) => got.push(f[4]!))
  // The second answers first: its font is handed over first, and the next number is asked for.
  await server.release(1)
  await vi.waitFor(() => expect(got).toEqual([1]))
  await server.release(2)
  await vi.waitFor(() => expect(got).toEqual([1, 2]))
  // Both run past the end: 3 and 4 are asked for, and nothing after the first missing one.
  await server.release(0)
  await server.release(4)
  await server.release(3)
  await done
  expect(got).toEqual([1, 2, 0])
  expect(server.most()).toBe(2)
  // One number past the first missing one at most.
  expect(server.asked.sort()).toEqual([0, 1, 2, 3, 4])
})

test('skips an attachment that is not a font', async () => {
  const server = serve(2, { notFont: 0 })
  const got: number[] = []
  const done = streamAttachmentFonts('/v', new AbortController().signal, (f) => got.push(f[4]!))
  for (const n of [0, 1, 2, 3]) await server.release(n)
  await done
  expect(got).toEqual([1])
})

test('stops asking after a failed request, and hands nothing over once aborted', async () => {
  const abort = new AbortController()
  vi.spyOn(globalThis, 'fetch').mockImplementation((input) =>
    String(input).endsWith('attachment-0') ? Promise.reject(new Error('offline')) : Promise.resolve(new Response(font(1))))
  const got: Uint8Array[] = []
  await streamAttachmentFonts('/v', abort.signal, (f) => got.push(f))
  expect(got).toHaveLength(1)
  expect(fetch).toHaveBeenCalledTimes(2)

  const aborted = new AbortController()
  aborted.abort()
  vi.mocked(fetch).mockClear()
  await streamAttachmentFonts('/v', aborted.signal, (f) => got.push(f))
  expect(fetch).not.toHaveBeenCalled()
})
