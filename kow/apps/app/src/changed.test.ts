import { QueryObserver } from '@tanstack/react-query'
import { createQueryClient } from '@kow/shared'
import { expect, it, vi } from 'vitest'
import { downloadsChanged, librariesChanged, titleFilesChanged, watchChanged } from './changed'

/** Opens a screen that reads `queryKey` and leaves it again. Returns how many requests that made. */
async function visit(client: ReturnType<typeof createQueryClient>, queryKey: string[]): Promise<number> {
  const queryFn = vi.fn(async () => 'answer')
  const leave = new QueryObserver(client, { queryKey, queryFn }).subscribe(() => {})
  await vi.waitFor(() => expect(client.isFetching()).toBe(0))
  leave()
  return queryFn.mock.calls.length
}

it('a screen opened again within the fresh time makes no request', async () => {
  const client = createQueryClient()
  expect(await visit(client, ['title-history', 'movie', 'm1'])).toBe(1)
  expect(await visit(client, ['title-history', 'movie', 'm1'])).toBe(0)
})

it.each([
  ['a download', downloadsChanged, ['title-history', 'movie', 'm1']],
  ['a download', downloadsChanged, ['download-queue']],
  ['a download', downloadsChanged, ['my-requests']],
  ['a download', downloadsChanged, ['jobs']],
  ['a title file', titleFilesChanged, ['title-files', 'series', 's1']],
  ['a title file', titleFilesChanged, ['series-languages', 's1']],
  ['a library', librariesChanged, ['directory']],
  ['watch progress', watchChanged, ['continue-watching', 's1']],
])('after a change to %s, the next visit reads the answer again', async (_what, changed, key) => {
  const client = createQueryClient()
  await visit(client, key)
  await visit(client, ['server-info'])
  changed(client)
  expect(client.isFetching()).toBe(0)
  expect(await visit(client, key)).toBe(1)
  expect(await visit(client, ['server-info'])).toBe(0)
})
