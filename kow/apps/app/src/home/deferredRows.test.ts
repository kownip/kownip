import { afterEach, expect, test } from 'vitest'
import { cacheRow, prioritizeRow, readCachedRow, scheduleRow } from './deferredRows'
import type { Title } from './model'

afterEach(() => localStorage.clear())

test('runs visible queued rows ahead of nearby rows without interrupting active requests', async () => {
  const release: Array<() => void> = []
  const started: string[] = []
  const active = Array.from({ length: 4 }, (_, index) => scheduleRow(`active-${index}`, false, () => new Promise<void>((resolve) => { release.push(resolve) })))
  const background = scheduleRow('background', false, async () => { started.push('background') })
  const nearby = scheduleRow('nearby', false, async () => { started.push('nearby') })
  prioritizeRow('nearby', true)
  release[0]!()
  await Promise.all([...active.slice(0, 1), nearby])
  expect(started[0]).toBe('nearby')
  release.slice(1).forEach((resolve) => resolve())
  await Promise.all([...active, background])
})

test('caps stored rows, keeps first-page entries, and separates users', () => {
  const title = { id: '1', title: 'Example' } as Title
  cacheRow('user-a', 'fixed:just_added', [title])
  for (let i = 0; i < 30; i++) cacheRow('user-a', `library:${i}`, [title])
  expect(Object.keys(JSON.parse(localStorage.getItem('user-a')!))).toHaveLength(24)
  expect(readCachedRow('user-a', 'fixed:just_added')?.items[0]?.title).toBe('Example')
  expect(readCachedRow('user-b', 'fixed:just_added')).toBeUndefined()
})
